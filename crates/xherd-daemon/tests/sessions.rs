//! Sessions of trusted hosts (#230, R4, R4a): `Daemon::revoke_untrusted_sessions`
//! and the failure limiter.

use std::sync::Arc;

use xherd_core::paths::Paths;
use xherd_daemon::settings::ConfigPatch;
use xherd_daemon::support::{TOKEN_SESSION, hash_token};
use xherd_daemon::*;

async fn start(home: &std::path::Path, trusted: &[&str], clock: Arc<dyn Clock>) -> Daemon {
    let paths = Paths::at(home);
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(home.join("ws").to_string_lossy().into_owned()),
        trusted_hosts: trusted.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    Daemon::start(paths, Options::new(Arc::new(FakeDriver::default()), clock))
        .await
        .unwrap()
}

async fn session(d: &Daemon, host: &str, secret: &str) {
    d.store
        .insert_token(
            &xherd_core::new_id(),
            TOKEN_SESSION,
            Some(host),
            None,
            &["*"],
            &hash_token(secret),
            d.clock.now(),
        )
        .await
        .unwrap();
}

async fn live(d: &Daemon, secret: &str) -> bool {
    d.store
        .find_token(&hash_token(secret))
        .await
        .unwrap()
        .is_some_and(|t| !t.revoked)
}

#[tokio::test]
async fn sessions_of_a_host_that_is_no_longer_trusted_are_revoked() {
    let home = tempfile::tempdir().unwrap();
    let d = start(
        home.path(),
        &["a.example.com", "b.example.com"],
        Arc::new(SystemClock),
    )
    .await;
    session(&d, "a.example.com", "sa").await;
    session(&d, "b.example.com", "sb").await;
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 0);

    d.save_config(ConfigPatch {
        trusted_hosts: Some(vec!["b.example.com".into()]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 1);
    assert!(!live(&d, "sa").await);
    assert!(live(&d, "sb").await);

    // Added back: the revoked session stays revoked.
    d.save_config(ConfigPatch {
        trusted_hosts: Some(vec!["a.example.com".into(), "b.example.com".into()]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 0);
    assert!(!live(&d, "sa").await);
}

#[tokio::test]
async fn revoking_sessions_bumps_the_revocation_counter_only_when_one_goes() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &["a.example.com"], Arc::new(SystemClock)).await;
    session(&d, "a.example.com", "sa").await;
    let rx = d.revocations.subscribe();
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 0);
    assert!(!rx.has_changed().unwrap());

    d.save_config(ConfigPatch {
        trusted_hosts: Some(vec![]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 1);
    assert!(rx.has_changed().unwrap());
}

#[tokio::test]
async fn sessions_of_an_untrusted_host_are_revoked_at_start_and_the_user_token_is_kept() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &["a.example.com"], Arc::new(SystemClock)).await;
    session(&d, "a.example.com", "sa").await;
    session(&d, "gone.example.com", "sg").await;
    let user = d.config.user_token.clone().unwrap();
    drop(d);

    let d = start_again(home.path()).await;
    assert!(live(&d, "sa").await);
    assert!(!live(&d, "sg").await);
    assert!(live(&d, &user).await, "the user token is not a session");
}

/// Starts on the existing data root without rewriting `config.json`.
async fn start_again(home: &std::path::Path) -> Daemon {
    Daemon::start(
        Paths::at(home),
        Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock)),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_limiter_follows_the_daemon_clock() {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000));
    let d = start(home.path(), &[], clock.clone()).await;
    for _ in 0..5 {
        assert!(!d.auth_limit.blocked(d.clock.now()));
        d.auth_limit.fail(d.clock.now());
    }
    assert!(d.auth_limit.blocked(d.clock.now()));
    clock.advance(60_000);
    assert!(!d.auth_limit.blocked(d.clock.now()));
}
