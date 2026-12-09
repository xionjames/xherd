//! Model provider connections (R3, R4, R5, R13): the store, the default and
//! the agent check. Secrets are write-only: a sentinel must never show.

use std::collections::BTreeMap;
use std::sync::Arc;

use xherd_core::agent_def::AgentDef;
use xherd_core::paths::Paths;
use xherd_daemon::providers::ProviderInput;
use xherd_daemon::settings::ConfigPatch;
use xherd_daemon::*;

const SENTINEL: &str = "sk-sentinel-5f1c9d";

struct T {
    home: tempfile::TempDir,
    d: Daemon,
}

async fn setup() -> T {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();
    let o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    let d = Daemon::start(paths, o).await.unwrap();
    std::mem::forget(ws);
    T { home, d }
}

fn input(secret: Option<&str>) -> ProviderInput {
    ProviderInput {
        provider: "custom-provider".into(),
        values: BTreeMap::from([("baseUrl".into(), "https://llm.example.com".into())]),
        secrets: secret
            .map(|s| BTreeMap::from([("apiKey".to_string(), s.to_string())]))
            .unwrap_or_default(),
    }
}

fn agent(name: &str, runtime: &str, provider: Option<&str>) -> AgentDef {
    serde_json::from_value(serde_json::json!({
        "name": name, "description": "d", "runtime": runtime, "provider": provider,
    }))
    .unwrap()
}

fn files_text(t: &T) -> (String, String) {
    let p = Paths::at(t.home.path());
    (
        std::fs::read_to_string(p.config()).unwrap(),
        std::fs::read_to_string(p.secrets()).unwrap_or_default(),
    )
}

#[tokio::test]
async fn a_connection_shows_only_whether_a_secret_is_set() {
    let t = setup().await;
    let v =
        t.d.create_provider("work", input(Some(SENTINEL)))
            .await
            .unwrap();
    assert_eq!(v.status, "ok");
    assert!(v.secrets["apiKey"].set);
    assert!(!serde_json::to_string(&v).unwrap().contains(SENTINEL));
    let all = serde_json::to_string(&t.d.connections().await.unwrap()).unwrap();
    assert!(!all.contains(SENTINEL));
    let (config, secrets) = files_text(&t);
    assert!(!config.contains(SENTINEL), "config.json holds no secret");
    assert!(secrets.contains(SENTINEL));
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(Paths::at(t.home.path()).secrets())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn an_omitted_secret_keeps_the_stored_one_and_an_empty_one_clears_it() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    let mut i = input(None);
    i.values
        .insert("baseUrl".into(), "https://other.example.com".into());
    let v = t.d.update_provider("work", i).await.unwrap();
    assert!(v.secrets["apiKey"].set);
    assert_eq!(v.values["baseUrl"], "https://other.example.com");
    assert!(files_text(&t).1.contains(SENTINEL));

    let v = t.d.update_provider("work", input(Some(""))).await.unwrap();
    assert!(!v.secrets["apiKey"].set);
    assert_eq!(v.status, "missing-values");
    assert!(!files_text(&t).1.contains(SENTINEL));
}

#[tokio::test]
async fn inputs_are_checked_against_the_plugin() {
    let t = setup().await;
    let mut i = input(Some(SENTINEL));
    i.provider = "nope".into();
    assert_eq!(
        t.d.create_provider("a", i).await.unwrap_err().code,
        "no_plugin"
    );
    let mut i = input(Some(SENTINEL));
    i.values.insert("apiKey".into(), SENTINEL.into());
    let e = t.d.create_provider("a", i).await.unwrap_err();
    assert_eq!(e.code, "bad_provider");
    assert!(!e.message.contains(SENTINEL));
    let mut i = input(Some(SENTINEL));
    i.values.insert("other".into(), "x".into());
    assert_eq!(
        t.d.create_provider("a", i).await.unwrap_err().code,
        "bad_provider"
    );
    assert_eq!(
        t.d.create_provider("bad name", input(None))
            .await
            .unwrap_err()
            .code,
        "bad_provider"
    );
    t.d.create_provider("a", input(Some(SENTINEL)))
        .await
        .unwrap();
    assert_eq!(
        t.d.create_provider("a", input(Some(SENTINEL)))
            .await
            .unwrap_err()
            .code,
        "name_taken"
    );
    assert_eq!(
        t.d.update_provider("zzz", input(None))
            .await
            .unwrap_err()
            .code,
        "unknown_provider"
    );
}

#[tokio::test]
async fn delete_is_refused_while_something_uses_the_connection() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    let e = t.d.delete_provider("work").await.unwrap_err();
    assert_eq!(e.code, "provider_in_use");
    assert!(e.message.contains("default"));
    assert_eq!(t.d.connection("work").await.unwrap().used_by, ["default"]);

    t.d.save_config(ConfigPatch {
        default_provider: Some(String::new()),
        ..Default::default()
    })
    .unwrap();
    t.d.create_agent(agent("writer", "claude-code", Some("work")))
        .await
        .unwrap();
    let e = t.d.delete_provider("work").await.unwrap_err();
    assert_eq!(e.code, "provider_in_use");
    assert!(e.message.contains("agent:writer"));

    t.d.delete_agent("writer").await.unwrap();
    t.d.delete_provider("work").await.unwrap();
    assert!(t.d.connections().await.unwrap().is_empty());
    assert!(!files_text(&t).1.contains(SENTINEL));
}

#[tokio::test]
async fn the_default_must_be_a_connection() {
    let t = setup().await;
    let e =
        t.d.save_config(ConfigPatch {
            default_provider: Some("ghost".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(e.code, "bad_config");
}

#[tokio::test]
async fn an_agent_needs_a_known_connection_that_supports_its_runtime() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    let e =
        t.d.create_agent(agent("a", "claude-code", Some("ghost")))
            .await
            .unwrap_err();
    assert_eq!(e.code, "unknown_provider");
    let e =
        t.d.create_agent(agent("b", "codex", Some("work")))
            .await
            .unwrap_err();
    assert_eq!(e.code, "provider_unsupported");
    t.d.create_agent(agent("c", "claude-code", Some("work")))
        .await
        .unwrap();
    t.d.create_agent(agent("d", "codex", None)).await.unwrap();
}

#[tokio::test]
async fn the_env_is_read_from_the_current_connection() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    let env =
        t.d.resolve_provider_env("work", "claude-code", None)
            .unwrap();
    assert!(env.iter().any(|(_, v)| v == SENTINEL));
    assert!(env.iter().any(|(_, v)| v == "https://llm.example.com"));

    t.d.update_provider("work", input(Some("sk-rotated-77")))
        .await
        .unwrap();
    let env =
        t.d.resolve_provider_env("work", "claude-code", None)
            .unwrap();
    assert!(env.iter().any(|(_, v)| v == "sk-rotated-77"));
    assert!(!env.iter().any(|(_, v)| v == SENTINEL));

    let e = t.d.resolve_provider_env("work", "codex", None).unwrap_err();
    assert_eq!(e.code, "provider_unavailable");
    let e =
        t.d.resolve_provider_env("ghost", "claude-code", None)
            .unwrap_err();
    assert_eq!(e.code, "provider_unavailable");

    t.d.update_provider("work", input(Some(""))).await.unwrap();
    let e =
        t.d.resolve_provider_env("work", "claude-code", None)
            .unwrap_err();
    assert_eq!(e.code, "provider_unavailable");
    assert!(!e.message.contains("sk-rotated-77"));
}

#[tokio::test]
async fn presets_list_the_installed_provider_plugins() {
    let t = setup().await;
    let names: Vec<String> = t.d.provider_presets().into_iter().map(|p| p.name).collect();
    assert!(names.contains(&"custom-provider".to_string()));
    assert!(names.contains(&"openrouter".to_string()));
}

// ---- the provider of a new job (T06, R5, R6) ----

fn git(dir: &std::path::Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success());
}

/// A daemon that can create jobs in a temp repo; the trust file is a fixture.
async fn job_setup() -> (T, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(
        repo.path(),
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    let trust = home.path().join("claude.json");
    std::fs::write(&trust, "{}").unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    let d = Daemon::start(paths, o).await.unwrap();
    std::mem::forget(ws);
    (T { home, d }, repo)
}

fn new_req(repo: &tempfile::TempDir, name: &str) -> xherd_core::new::NewJob {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "repo": repo.path().to_string_lossy(),
        "prompt": "go",
        "flow": "none",
    }))
    .unwrap()
}

async fn connect(t: &T, name: &str) {
    t.d.create_provider(name, input(Some(SENTINEL)))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_job_keeps_the_requested_provider_by_name_only() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut r = new_req(&repo, "j1");
    r.provider = Some("work".into());
    let j = t.d.new_job(r).await.unwrap();
    assert_eq!(j.provider.as_deref(), Some("work"));
    assert_eq!(j.runtime.as_deref(), Some("claude-code"));
    let all = serde_json::to_string(&j).unwrap();
    assert!(!all.contains(SENTINEL));
    let job_json = std::fs::read_to_string(
        std::path::Path::new(j.workdir.as_deref().unwrap()).join(".xherd/job.json"),
    )
    .unwrap();
    assert!(!job_json.contains(SENTINEL));
    assert!(!j.launch.unwrap().join(" ").contains(SENTINEL));
}

#[tokio::test]
async fn the_default_applies_when_nothing_is_chosen() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    let j = t.d.new_job(new_req(&repo, "j1")).await.unwrap();
    assert_eq!(j.provider.as_deref(), Some("work"));
    // an explicit choice beats the default
    connect(&t, "other").await;
    let mut r = new_req(&repo, "j2");
    r.provider = Some("other".into());
    assert_eq!(
        t.d.new_job(r).await.unwrap().provider.as_deref(),
        Some("other")
    );
}

#[tokio::test]
async fn an_unknown_or_unsupported_choice_is_refused_and_an_unsupported_default_ignored() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut r = new_req(&repo, "j1");
    r.provider = Some("ghost".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "unknown_provider");
    // the connection supports claude-code and opencode, not codex
    assert_eq!(
        t.d.check_provider_for("work", "codex").unwrap_err().code,
        "provider_unsupported"
    );
    assert_eq!(t.d.resolve_provider(None, "codex").unwrap(), None);
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(t.d.resolve_provider(None, "codex").unwrap(), None);
    assert_eq!(
        t.d.resolve_provider(Some("work"), "codex")
            .unwrap_err()
            .code,
        "provider_unsupported"
    );
    assert_eq!(
        t.d.resolve_provider(None, "claude-code")
            .unwrap()
            .as_deref(),
        Some("work")
    );
}

#[tokio::test]
async fn an_agents_provider_goes_into_its_snapshot() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    t.d.create_agent(agent("writer", "claude-code", Some("work")))
        .await
        .unwrap();
    let mut r = new_req(&repo, "j1");
    r.agent = Some("writer".into());
    let j = t.d.new_agent_job("writer", r).await.unwrap();
    assert_eq!(j.agent().unwrap().provider.as_deref(), Some("work"));
    assert_eq!(j.provider, None);
    assert!(!serde_json::to_string(&j).unwrap().contains(SENTINEL));
}
