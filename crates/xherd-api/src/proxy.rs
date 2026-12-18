//! Host-routed port proxy (#192, sandbox only): a page opened at
//! `http://<port>-<job>.localhost:<daemon port>/` reaches the job's own port.

use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper::upgrade::OnUpgrade;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use xherd_core::new::check_name;
use xherd_daemon::supervisor::PORT_BLOCK;
use xherd_daemon::{Daemon, UserAction};

use crate::{ApiError, proxy_local};

/// Runs before every route when `sandbox` is on. A `Host` that is not
/// `<port>-<job>.localhost` goes on to the normal routes (R5); one that is
/// goes through the address check (R2) and the job's own port block (R3),
/// then is forwarded to the port (R1); it never reaches a route.
pub(crate) async fn middleware(State(d): State<Daemon>, req: Request, next: Next) -> Response {
    let Some((port, name)) = parse_host(req.headers()) else {
        return next.run(req).await;
    };
    let (mut parts, body) = req.into_parts();
    if !proxy_local(&mut parts, &d).await {
        return refuse(StatusCode::FORBIDDEN, "not_local", "not a local request");
    }
    let allowed = match d.action(&name, UserAction::Get).await {
        Ok(job) => {
            job.name == name
                && job.status.is_live()
                && job.port_base.is_some_and(|b| {
                    port >= b && u32::from(port) < u32::from(b) + u32::from(PORT_BLOCK)
                })
        }
        Err(_) => false,
    };
    if !allowed {
        return refuse(
            StatusCode::FORBIDDEN,
            "port_not_allowed",
            "that port is not one of this job's ports",
        );
    }
    forward(parts, body, port).await
}

fn unreachable() -> Response {
    refuse(
        StatusCode::BAD_GATEWAY,
        "port_unreachable",
        "nothing answers on that port",
    )
}

/// Headers that describe one connection, not the message (RFC 9110 §7.6.1).
const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Removes the hop-by-hop headers, and the ones the `Connection` header names.
fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();
    for n in named {
        headers.remove(n);
    }
    for n in HOP_BY_HOP {
        headers.remove(n);
    }
}

/// Sends the request to `localhost:<port>` (R1; the connector tries `::1` and
/// `127.0.0.1` in turn, so a service on either address answers) and streams the answer back.
/// The browser's credentials never go on (R4): the page behind the port is
/// not xherd and must not get the UI's cookie or token.
async fn forward(mut parts: axum::http::request::Parts, body: Body, port: u16) -> Response {
    static CLIENT: OnceLock<Client<HttpConnector, Body>> = OnceLock::new();
    let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let Ok(uri) = format!("http://localhost:{port}{path}").parse::<Uri>() else {
        return unreachable();
    };
    // An upgrade (WebSocket) keeps its two hop-by-hop headers (R1).
    let upgrade = upgrade_header(&parts.headers);
    let client_side = upgrade
        .as_ref()
        .and_then(|_| parts.extensions.remove::<OnUpgrade>());
    strip_hop_by_hop(&mut parts.headers);
    if let Some(u) = &upgrade {
        parts
            .headers
            .insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        parts.headers.insert(header::UPGRADE, u.clone());
    }
    parts.headers.remove(header::COOKIE);
    parts.headers.remove(header::AUTHORIZATION);
    parts.headers.insert(
        header::HOST,
        HeaderValue::from_str(&format!("127.0.0.1:{port}")).expect("a host is a header value"),
    );
    parts.uri = uri;
    // No idle pool: a dev server that restarts must not leave dead connections.
    let client = CLIENT.get_or_init(|| {
        Client::builder(TokioExecutor::new())
            .pool_max_idle_per_host(0)
            .build_http()
    });
    let Ok(mut res) = client.request(Request::from_parts(parts, body)).await else {
        return unreachable();
    };
    if res.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(client_side) = client_side
        && let Some(backend_side) = res.extensions_mut().remove::<OnUpgrade>()
    {
        let upgrade = res.headers().get(header::UPGRADE).cloned();
        let (mut head, _) = res.into_parts();
        strip_hop_by_hop(&mut head.headers);
        head.headers
            .insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        if let Some(u) = upgrade {
            head.headers.insert(header::UPGRADE, u);
        }
        tokio::spawn(async move {
            if let (Ok(c), Ok(b)) = (client_side.await, backend_side.await) {
                let _ =
                    tokio::io::copy_bidirectional(&mut TokioIo::new(c), &mut TokioIo::new(b)).await;
            }
        });
        return Response::from_parts(head, Body::empty());
    }
    let (mut head, body) = res.into_parts();
    strip_hop_by_hop(&mut head.headers);
    drop_cookie_domains(&mut head.headers);
    Response::from_parts(head, Body::new(body))
}

/// The `Upgrade` value of a request that asks for one (`Connection: upgrade`).
fn upgrade_header(headers: &HeaderMap) -> Option<HeaderValue> {
    let asks = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
    asks.then(|| headers.get(header::UPGRADE).cloned())
        .flatten()
}

/// A cookie with `Domain=` would leak to the sibling `<port>-<job>.localhost`
/// origins; without it the cookie belongs to this origin only.
fn drop_cookie_domains(headers: &mut HeaderMap) {
    let cookies: Vec<HeaderValue> = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .cloned()
        .collect();
    headers.remove(header::SET_COOKIE);
    for c in cookies {
        let cleaned = c.to_str().ok().map(|s| {
            s.split(';')
                .filter(|a| !a.trim_start().to_ascii_lowercase().starts_with("domain="))
                .collect::<Vec<_>>()
                .join(";")
        });
        if let Some(v) = cleaned.and_then(|s| HeaderValue::from_str(&s).ok()) {
            headers.append(header::SET_COOKIE, v);
        }
    }
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    ApiError::new(status, code, message).into_response()
}

/// `<port>-<job>` from the `Host` header: the label before `.localhost`, with
/// an optional `:<daemon port>`. Case-insensitive; the job must be a valid job
/// name and the port 1..=65535.
pub(crate) fn parse_host(headers: &HeaderMap) -> Option<(u16, String)> {
    let host = headers
        .get(header::HOST)?
        .to_str()
        .ok()?
        .to_ascii_lowercase();
    let name = match host.rsplit_once(':') {
        Some((n, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => n,
        Some(_) => return None,
        None => host.as_str(),
    };
    let label = name.strip_suffix(".localhost")?;
    let (port, job) = label.split_once('-')?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
    check_name(job).ok()?;
    Some((port, job.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(h: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(header::HOST, h.parse().unwrap());
        m
    }

    #[test]
    fn parses_valid_hosts() {
        assert_eq!(
            parse_host(&host("41000-my-job.localhost:4740")),
            Some((41000, "my-job".into()))
        );
        assert_eq!(
            parse_host(&host("41000-job.localhost")),
            Some((41000, "job".into()))
        );
        assert_eq!(
            parse_host(&host("41000-MY-Job.LOCALHOST:4740")),
            Some((41000, "my-job".into()))
        );
    }

    #[test]
    fn rejects_everything_else() {
        for h in [
            "localhost:4740",
            "41000-job.example.com",
            "41000-job.localhost.evil.com",
            "job.localhost",
            "-job.localhost",
            "41000-.localhost",
            "0-job.localhost",
            "65536-job.localhost",
            "99999999-job.localhost",
            "4x-job.localhost",
            "41000--job.localhost",
            "41000-job_x.localhost",
            "41000-job.localhost:",
            "41000-job.localhost:ab",
        ] {
            assert_eq!(parse_host(&host(h)), None, "{h}");
        }
        assert_eq!(parse_host(&HeaderMap::new()), None);
    }
}
