//! Notices sent as Web Push to a local fake push service (#230: R12, R13, R14).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ring::agreement::{ECDH_P256, EphemeralPrivateKey};
use ring::rand::SystemRandom;
use xherd_core::paths::Paths;
use xherd_daemon::push::b64;
use xherd_daemon::support::{Change, SCOPE_STEER, TOKEN_DEVICE, hash_token, mint_token};
use xherd_daemon::*;

type Seen = Arc<Mutex<Vec<(String, Vec<(String, String)>, usize)>>>;

/// A push service: answers 410 for paths starting `/gone`, 201 otherwise.
fn fake_service() -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or("").to_string();
            let mut headers = Vec::new();
            let mut length = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    let (k, v) = (k.to_ascii_lowercase(), v.trim().to_string());
                    if k == "content-length" {
                        length = v.parse().unwrap();
                    }
                    headers.push((k, v));
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let code = if path.starts_with("/gone") {
                "410 Gone"
            } else {
                "201 Created"
            };
            log.lock().unwrap().push((path, headers, body.len()));
            let _ = stream.write_all(
                format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            );
        }
    });
    (port, seen)
}

async fn start(home: &std::path::Path) -> Daemon {
    let paths = Paths::at(home);
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(home.join("ws").to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    o.builtin_plugins.clear();
    o.push_allow_local = true;
    Daemon::start(paths, o).await.unwrap()
}

fn keys() -> (String, String) {
    let k = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
    (
        b64(k.compute_public_key().unwrap().as_ref()),
        b64(&[9u8; 16]),
    )
}

async fn subscribe(d: &Daemon, port: u16, path: &str, token: Option<String>) -> String {
    let (p, a) = keys();
    let endpoint = format!("http://127.0.0.1:{port}/{path}");
    d.push_subscribe(&endpoint, &p, &a, token).await.unwrap();
    endpoint
}

async fn wait_for(seen: &Seen, n: usize) {
    for _ in 0..200 {
        if seen.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn notify(d: &Daemon, kind: &str) {
    d.hub
        .send(Change::Notify {
            job_id: "j1".into(),
            kind: kind.into(),
            text: "SC-1: design waits for you".into(),
        })
        .unwrap();
}

#[tokio::test]
async fn every_notice_posts_once_per_subscription_with_the_push_headers() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path()).await;
    let (port, seen) = fake_service();
    subscribe(&d, port, "a", None).await;
    subscribe(&d, port, "b", None).await;
    notify(&d, "gate");
    wait_for(&seen, 2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    let mut paths: Vec<_> = seen.iter().map(|s| s.0.as_str()).collect();
    paths.sort();
    assert_eq!(paths, ["/a", "/b"]);
    let h = |name: &str| {
        seen[0]
            .1
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(h("content-encoding").as_deref(), Some("aes128gcm"));
    assert_eq!(h("ttl").as_deref(), Some("3600"));
    assert_eq!(h("urgency").as_deref(), Some("high"));
    assert!(h("authorization").unwrap().starts_with("vapid t="));
    assert!(seen[0].2 > 86, "an encrypted record, not plain text");
}

#[tokio::test]
async fn a_gone_subscription_is_removed() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path()).await;
    let (port, seen) = fake_service();
    let gone = subscribe(&d, port, "gone", None).await;
    let kept = subscribe(&d, port, "kept", None).await;
    notify(&d, "idle");
    wait_for(&seen, 2).await;
    for _ in 0..100 {
        if d.push_sweep().await.unwrap().len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let live: Vec<_> = d
        .push_sweep()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.endpoint)
        .collect();
    assert_eq!(live, [kept]);
    assert!(!d.push_unsubscribe(&gone).await.unwrap());
}

#[tokio::test]
async fn a_revoked_device_gets_nothing() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path()).await;
    let (port, seen) = fake_service();
    let token = mint_token(
        &d.store,
        TOKEN_DEVICE,
        Some("h"),
        &[SCOPE_STEER],
        d.clock.now(),
    )
    .await
    .unwrap();
    let id = d
        .store
        .find_token(&hash_token(&token))
        .await
        .unwrap()
        .unwrap()
        .id;
    subscribe(&d, port, "phone", Some(id.clone())).await;
    assert!(d.store.revoke_token_id(&id, d.clock.now()).await.unwrap());
    notify(&d, "gate");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(seen.lock().unwrap().is_empty());
    assert!(d.push_sweep().await.unwrap().is_empty());
}
