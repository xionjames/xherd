//! Host-routed port proxy (#192, sandbox only): a page opened at
//! `http://<port>-<job>.localhost:<daemon port>/` reaches the job's own port.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use xherd_core::new::check_name;
use xherd_daemon::supervisor::PORT_BLOCK;
use xherd_daemon::{Daemon, UserAction};

use crate::{ApiError, proxy_local};

/// Runs before every route when `sandbox` is on. A `Host` that is not
/// `<port>-<job>.localhost` goes on to the normal routes (R5); one that is
/// goes through the address check (R2) and the job's own port block (R3),
/// never past them to a route.
pub(crate) async fn middleware(State(d): State<Daemon>, req: Request, next: Next) -> Response {
    let Some((port, name)) = parse_host(req.headers()) else {
        return next.run(req).await;
    };
    let (mut parts, _body) = req.into_parts();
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
    refuse(
        StatusCode::BAD_GATEWAY,
        "port_unreachable",
        "nothing answers on that port",
    )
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
