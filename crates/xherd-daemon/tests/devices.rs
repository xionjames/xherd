//! Pairing codes and the device list (#230, part 2: R1, R3, R8, R9).

use std::sync::Arc;

use xherd_core::paths::Paths;
use xherd_daemon::support::{ManualClock, PAIR_CODE_MS, SCOPE_STEER, TOKEN_DEVICE, hash_token};
use xherd_daemon::*;

const HOST: &str = "box.example.com";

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

#[tokio::test]
async fn a_code_redeems_once_into_a_device_token() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    let p = d.pair_code(None).unwrap();
    assert_eq!(p.host, HOST);
    assert_eq!(p.code.len(), 10);
    assert_eq!(p.url, format!("https://{HOST}/#/pair/{}", p.code));

    let token = d.redeem_pair(&p.code, HOST, "  My phone ").await.unwrap();
    let row = d
        .store
        .find_token(&hash_token(&token))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.kind, TOKEN_DEVICE);
    assert_eq!(row.scopes, [SCOPE_STEER]);
    assert_eq!(row.subject.as_deref(), Some(HOST));
    assert_eq!(row.label.as_deref(), Some("My phone"));

    let again = d.redeem_pair(&p.code, HOST, "Other").await.unwrap_err();
    assert_eq!(again.code, "bad_code");
}

#[tokio::test]
async fn a_code_fails_after_ten_minutes() {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000));
    let d = start(home.path(), &[HOST], clock.clone()).await;
    let p = d.pair_code(None).unwrap();
    assert_eq!(p.expires_at, 1_000 + PAIR_CODE_MS);
    clock.advance(PAIR_CODE_MS);
    let e = d.redeem_pair(&p.code, HOST, "Phone").await.unwrap_err();
    assert_eq!(e.code, "bad_code");

    // Just inside the window it works.
    let p = d.pair_code(None).unwrap();
    clock.advance(PAIR_CODE_MS - 1);
    d.redeem_pair(&p.code, HOST, "Phone").await.unwrap();
}

#[tokio::test]
async fn a_newer_code_replaces_the_older_one() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    let old = d.pair_code(None).unwrap();
    let new = d.pair_code(None).unwrap();
    assert_eq!(
        d.redeem_pair(&old.code, HOST, "Phone")
            .await
            .unwrap_err()
            .code,
        "bad_code"
    );
    // A wrong guess leaves the live code alone.
    d.redeem_pair(&new.code, HOST, "Phone").await.unwrap();
}

#[tokio::test]
async fn a_code_is_bound_to_its_host() {
    let home = tempfile::tempdir().unwrap();
    let d = start(
        home.path(),
        &[HOST, "other.example.com"],
        Arc::new(SystemClock),
    )
    .await;
    let p = d.pair_code(Some("other.example.com")).unwrap();
    assert_eq!(p.host, "other.example.com");
    assert_eq!(
        d.redeem_pair(&p.code, HOST, "Phone")
            .await
            .unwrap_err()
            .code,
        "bad_code"
    );
    d.redeem_pair(&p.code, "other.example.com", "Phone")
        .await
        .unwrap();
}

#[tokio::test]
async fn pairing_needs_a_trusted_host() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[], Arc::new(SystemClock)).await;
    assert_eq!(d.pair_code(None).unwrap_err().code, "no_trusted_host");

    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    assert_eq!(
        d.pair_code(Some("nope.example.com")).unwrap_err().code,
        "unknown_host"
    );
}

#[tokio::test]
async fn names_are_checked_and_a_bad_name_keeps_the_code() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    let p = d.pair_code(None).unwrap();
    for bad in ["", "   ", "a\nb", &"x".repeat(41)] {
        let e = d.redeem_pair(&p.code, HOST, bad).await.unwrap_err();
        assert_eq!(e.code, "bad_name", "{bad:?}");
    }
    d.redeem_pair(&p.code, HOST, &"x".repeat(40)).await.unwrap();
}

#[tokio::test]
async fn devices_are_listed_and_revoked_by_id() {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(5_000));
    let d = start(home.path(), &[HOST], clock.clone()).await;
    assert!(d.devices().await.unwrap().is_empty());

    let p = d.pair_code(None).unwrap();
    let token = d.redeem_pair(&p.code, HOST, "Phone").await.unwrap();
    let list = d.devices().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Phone");
    assert_eq!(list[0].host, HOST);
    assert_eq!(list[0].paired_at, 5_000);
    assert_eq!(list[0].last_seen, None);

    let id = list[0].id.clone();
    d.store.touch_token(&id, 7_000).await.unwrap();
    assert_eq!(d.devices().await.unwrap()[0].last_seen, Some(7_000));

    assert_eq!(
        d.revoke_device("nope").await.unwrap_err().code,
        "unknown_device"
    );
    d.revoke_device(&id).await.unwrap();
    assert!(d.devices().await.unwrap().is_empty());
    assert!(
        d.store
            .find_token(&hash_token(&token))
            .await
            .unwrap()
            .unwrap()
            .revoked
    );
    assert_eq!(
        d.revoke_device(&id).await.unwrap_err().code,
        "unknown_device"
    );
}

#[tokio::test]
async fn only_devices_can_be_revoked_by_this_call() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    d.store
        .insert_token(
            "s1",
            xherd_daemon::support::TOKEN_SESSION,
            Some(HOST),
            None,
            &["*"],
            &hash_token("sess"),
            1,
        )
        .await
        .unwrap();
    assert_eq!(
        d.revoke_device("s1").await.unwrap_err().code,
        "unknown_device"
    );
    assert!(d.store.token_live("s1").await.unwrap());
}

async fn pair(d: &Daemon, host: &str, name: &str) -> String {
    let p = d.pair_code(Some(host)).unwrap();
    d.redeem_pair(&p.code, host, name).await.unwrap()
}

async fn live(d: &Daemon, secret: &str) -> bool {
    d.store
        .find_token(&hash_token(secret))
        .await
        .unwrap()
        .is_some_and(|t| !t.revoked)
}

#[tokio::test]
async fn revoking_a_device_bumps_the_counter() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    let rx = d.revocations.subscribe();
    pair(&d, HOST, "Phone").await;
    assert!(!rx.has_changed().unwrap(), "pairing is not a revocation");
    let id = d.devices().await.unwrap()[0].id.clone();
    d.revoke_device(&id).await.unwrap();
    assert!(rx.has_changed().unwrap());
}

#[tokio::test]
async fn host_removal_revokes_its_devices_and_bumps_the_counter() {
    let home = tempfile::tempdir().unwrap();
    let other = "other.example.com";
    let d = start(home.path(), &[HOST, other], Arc::new(SystemClock)).await;
    let a = pair(&d, HOST, "A").await;
    let b = pair(&d, other, "B").await;
    let mut rx = d.revocations.subscribe();

    d.save_config(xherd_daemon::settings::ConfigPatch {
        trusted_hosts: Some(vec![other.into()]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 1);
    assert!(!live(&d, &a).await);
    assert!(live(&d, &b).await);
    assert!(rx.has_changed().unwrap());
    rx.borrow_and_update();

    // Nothing left to revoke: no bump.
    assert_eq!(d.revoke_untrusted_sessions().await.unwrap(), 0);
    assert!(!rx.has_changed().unwrap());
}

#[tokio::test]
async fn rotation_replaces_the_user_token_and_revokes_the_rest() {
    let home = tempfile::tempdir().unwrap();
    let d = start(home.path(), &[HOST], Arc::new(SystemClock)).await;
    let old = d.config.user_token.clone().unwrap();
    let device = pair(&d, HOST, "Phone").await;
    d.store
        .insert_token(
            "s1",
            xherd_daemon::support::TOKEN_SESSION,
            Some(HOST),
            None,
            &["*"],
            &hash_token("sess"),
            1,
        )
        .await
        .unwrap();
    let rx = d.revocations.subscribe();

    d.rotate_user_token().await.unwrap();

    let new = d.saved_config().unwrap().user_token.unwrap();
    assert_ne!(new, old);
    assert!(live(&d, &new).await);
    assert!(!live(&d, &old).await);
    assert!(!live(&d, &device).await);
    assert!(!live(&d, "sess").await);
    assert!(rx.has_changed().unwrap());
    // Only one live user row remains.
    assert_eq!(
        d.store
            .list_tokens(xherd_daemon::support::TOKEN_USER)
            .await
            .unwrap()
            .len(),
        1
    );
}
