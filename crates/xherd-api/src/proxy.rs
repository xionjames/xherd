//! Host-routed port proxy (#192, sandbox only): a page opened at
//! `http://<port>-<job>.localhost:<daemon port>/` reaches the job's own port.

use axum::http::{HeaderMap, header};
use xherd_core::new::check_name;

/// `<port>-<job>` from the `Host` header: the label before `.localhost`, with
/// an optional `:<daemon port>`. Case-insensitive; the job must be a valid job
/// name and the port 1..=65535.
#[allow(dead_code)] // used by the middleware (T02)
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
