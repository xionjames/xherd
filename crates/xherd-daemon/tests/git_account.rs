//! Account lookup (R8): the refusals that need no network, helper or token.

use std::sync::Arc;

use xherd_core::paths::Paths;
use xherd_daemon::*;

#[tokio::test]
async fn account_lookup_refuses_hosts_it_cannot_read() {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::at(home.path().join("data"));
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(home.path().join("ws").to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    o.scheduler = None;
    let d = Daemon::start(paths, o).await.unwrap();

    // Not a host name (it would reach the credential helper's input).
    for bad in ["", "gitlab.com\nprotocol=http", "a b.gitlab.io"] {
        let e = d.git_account(bad).await.unwrap_err();
        assert_eq!(e.code, "bad_host", "{bad:?}");
    }

    // No provider claims the host.
    let e = d.git_account("git.example.com").await.unwrap_err();
    assert_eq!(e.code, "no_provider", "{}", e.message);

    // The bitbucket plugin claims it but declares no account mapping.
    let e = d.git_account("bitbucket.org").await.unwrap_err();
    assert_eq!(e.code, "no_account", "{}", e.message);

    // /git/hosts says which providers can be asked.
    let hosts = d.git_hosts();
    let account = |name: &str| {
        hosts["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .map(|p| p["account"].clone())
    };
    assert_eq!(account("github"), Some(true.into()));
    assert_eq!(account("gitlab"), Some(true.into()));
    assert_eq!(account("bitbucket"), Some(false.into()));
}
