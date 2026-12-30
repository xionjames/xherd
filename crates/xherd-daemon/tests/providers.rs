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
    ws: std::path::PathBuf,
    fake: Arc<FakeDriver>,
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
    let fake = Arc::new(FakeDriver::default());
    let o = Options::new(fake.clone(), Arc::new(SystemClock));
    let d = Daemon::start(paths, o).await.unwrap();
    let wsp = ws.path().to_path_buf();
    std::mem::forget(ws);
    T {
        home,
        ws: wsp,
        fake,
        d,
    }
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
async fn an_archived_agent_does_not_hold_a_connection() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    t.d.create_agent(agent("writer", "claude-code", Some("work")))
        .await
        .unwrap();
    t.d.archive_agent("writer", true).await.unwrap();
    assert!(t.d.connection("work").await.unwrap().used_by.is_empty());
    t.d.delete_provider("work").await.unwrap();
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

/// The setup checks of group `providers`, as (id, ok, detail).
async fn problems(t: &T) -> Vec<(String, bool, String)> {
    let checks = t.d.checks(&|_| None).await;
    let text = serde_json::to_string(&checks).unwrap();
    assert!(!text.contains(SENTINEL));
    checks
        .into_iter()
        .filter(|c| c.group == "providers")
        .inspect(|c| assert!(!c.required))
        .map(|c| (c.id, c.ok, c.detail))
        .collect()
}

#[tokio::test]
async fn setup_checks_show_connection_problems() {
    let t = setup().await;
    t.d.create_provider("work", input(Some(SENTINEL)))
        .await
        .unwrap();
    assert!(problems(&t).await.is_empty(), "nothing names a connection");

    t.d.create_agent(agent("writer", "claude-code", Some("work")))
        .await
        .unwrap();
    t.d.create_agent(agent("old", "claude-code", Some("work")))
        .await
        .unwrap();
    t.d.archive_agent("old", true).await.unwrap();
    for (name, runtime, provider) in [("other", Some("pi"), "work"), ("lost", None, "ghost")] {
        let p = serde_json::from_value(serde_json::json!({
            "name": name, "match": [format!("/work/{name}")], "runtime": runtime,
            "provider": provider,
        }))
        .unwrap();
        t.d.create_profile(p).await.unwrap();
    }
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();

    let found = problems(&t).await;
    let state: Vec<(&str, bool)> = found.iter().map(|(i, ok, _)| (i.as_str(), *ok)).collect();
    assert_eq!(
        state,
        [
            ("provider:agent:writer", true),
            ("provider:profile:other", false),
            ("provider:profile:lost", false),
            ("provider:default", true),
        ]
    );
    assert!(found[1].2.contains("does not support pi"), "{}", found[1].2);
    assert!(found[2].2.contains("ghost"), "{}", found[2].2);

    // The default provider is ignored for a runtime it does not support.
    let paths = Paths::at(t.home.path());
    let (mut c, _) = xherd_core::config::Config::load(&paths.config()).unwrap();
    c.default_runtime = "pi".into();
    c.save(&paths.config()).unwrap();
    let found = problems(&t).await;
    assert!(found[3].1);
    assert!(found[3].2.contains("does not support pi"), "{}", found[3].2);

    t.d.update_provider("work", input(Some(""))).await.unwrap();
    let found = problems(&t).await;
    assert!(!found[0].1 && !found[3].1);
    assert!(found[0].2.contains("apiKey"), "{}", found[0].2);

    t.d.save_config(ConfigPatch {
        disabled_plugins: Some(vec!["custom-provider".into()]),
        ..Default::default()
    })
    .unwrap();
    let found = problems(&t).await;
    assert!(!found[0].1);
    assert!(found[0].2.contains("switched off"), "{}", found[0].2);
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
        t.d.create_agent(agent("b", "pi", Some("work")))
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

    let e = t.d.resolve_provider_env("work", "pi", None).unwrap_err();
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
    assert!(names.contains(&"bedrock".to_string()));
    assert!(names.contains(&"ollama".to_string()));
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
    job_setup_with(|_| {}).await
}

async fn job_setup_with(tweak: impl FnOnce(&mut Options)) -> (T, tempfile::TempDir) {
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
    let fake = Arc::new(FakeDriver::default());
    let mut o = Options::new(fake.clone(), Arc::new(SystemClock));
    let trust = home.path().join("claude.json");
    std::fs::write(&trust, "{}").unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    tweak(&mut o);
    let d = Daemon::start(paths, o).await.unwrap();
    let wsp = ws.path().to_path_buf();
    std::mem::forget(ws);
    (
        T {
            home,
            ws: wsp,
            fake,
            d,
        },
        repo,
    )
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
    // the connection has no entry for pi
    assert_eq!(
        t.d.check_provider_for("work", "pi").unwrap_err().code,
        "provider_unsupported"
    );
    assert_eq!(t.d.resolve_provider(None, "pi").unwrap(), None);
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(t.d.resolve_provider(None, "pi").unwrap(), None);
    assert_eq!(
        t.d.resolve_provider(Some("work"), "pi").unwrap_err().code,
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
    // the agent's tier is for the runtime's own login, not the connection (R9)
    assert_eq!(j.agent().unwrap().model, None);
    assert_eq!(j.model, None);
    assert!(!serde_json::to_string(&j).unwrap().contains(SENTINEL));
}

// ---- the env at every spawn (T07, R7, R8, R13) ----

async fn started(t: &T, name: &str) -> String {
    let prefix = format!("start {name} ");
    for _ in 0..300 {
        if let Some(c) = t.fake.calls().iter().find(|c| c.starts_with(&prefix)) {
            return c.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("{name} never started: {:?}", t.fake.calls());
}

fn tree_text(dir: &std::path::Path, out: &mut String) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            tree_text(&p, out);
        } else if let Ok(s) = std::fs::read_to_string(&p) {
            out.push_str(&s);
        }
    }
}

#[tokio::test]
async fn the_runtime_starts_through_the_launcher_and_the_key_is_only_in_the_env_file() {
    use std::os::unix::fs::PermissionsExt;
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut r = new_req(&repo, "j1");
    r.provider = Some("work".into());
    let j = t.d.new_job(r).await.unwrap();
    let call = started(&t, "j1").await;
    let file = t.ws.join(".xherd-providers").join(format!("{}.env", j.id));
    assert!(call.contains(" sh -c "), "{call}");
    assert!(call.contains(file.to_str().unwrap()), "{call}");
    assert!(!call.contains(SENTINEL), "the key is in the argv: {call}");
    // The file holds the key, for the owner only.
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(SENTINEL));
    assert!(text.contains("ANTHROPIC_BASE_URL='https://llm.example.com'"));
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Nowhere else: worktree, job.json, API JSON, events, the data root.
    let wd = std::path::Path::new(j.workdir.as_deref().unwrap());
    let mut seen = String::new();
    tree_text(&wd.join(".xherd"), &mut seen);
    tree_text(t.home.path(), &mut seen);
    let events = t.d.store.events(&j.id, 1000).await.unwrap();
    for e in &events {
        seen.push_str(&format!("{} {:?}", e.kind, e.payload));
    }
    let now = t.d.action(&j.id, UserAction::Get).await.unwrap();
    seen.push_str(&serde_json::to_string(&now).unwrap());
    let secrets = std::fs::read_to_string(Paths::at(t.home.path()).secrets()).unwrap();
    // (secrets.json is the one place the key lives besides the env file)
    assert!(secrets.contains(SENTINEL));
    seen = seen.replace(&secrets, "");
    assert!(!seen.contains(SENTINEL), "the key leaked");
}

#[tokio::test]
async fn codex_gets_the_endpoint_as_arguments_and_the_key_only_in_the_env_file() {
    let t = setup().await;
    connect(&t, "work").await;
    let argv =
        t.d.provider_env()
            .wrap(
                "jobx",
                Some("work"),
                "codex",
                Some("m1"),
                ["codex", "--model", "m1"].map(String::from).to_vec(),
            )
            .await
            .unwrap()
            .join(" ");
    assert!(
        argv.contains("codex --model m1 -c model_provider=\"xherd\""),
        "{argv}"
    );
    assert!(
        argv.contains("model_providers.xherd.base_url=\"https://llm.example.com\""),
        "{argv}"
    );
    assert!(!argv.contains(SENTINEL), "the key is in the argv: {argv}");
    let file = std::fs::read_to_string(t.ws.join(".xherd-providers/jobx.env")).unwrap();
    assert!(file.contains(&format!("LLM_PROVIDER_API_KEY='{SENTINEL}'")));
}

#[tokio::test]
async fn opencode_gets_the_endpoint_as_its_own_provider_and_model() {
    let t = setup().await;
    connect(&t, "work").await;
    let argv =
        t.d.provider_env()
            .wrap(
                "jobx",
                Some("work"),
                "opencode",
                Some("m1"),
                ["opencode", "--model", "m1"].map(String::from).to_vec(),
            )
            .await
            .unwrap()
            .join(" ");
    assert!(argv.ends_with("opencode --model xherd/m1"), "{argv}");
    assert!(!argv.contains(SENTINEL), "the key is in the argv: {argv}");
    let file = std::fs::read_to_string(t.ws.join(".xherd-providers/jobx.env")).unwrap();
    assert!(file.contains(&format!("LLM_PROVIDER_API_KEY='{SENTINEL}'")));
    assert!(file.contains("LLM_PROVIDER_CONFIG='{\"xherd\""), "{file}");
    assert!(!file.contains("OPENAI_"), "{file}");
    assert_eq!(file.matches(SENTINEL).count(), 1);
}

#[tokio::test]
async fn a_connection_that_needs_a_model_refuses_a_job_without_one() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let opencode = |name: &str| {
        let mut r = new_req(&repo, name);
        r.runtime = Some("opencode".into());
        r
    };
    let mut r = opencode("j1");
    r.provider = Some("work".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "model_required");
    // the default connection is not skipped either
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    let e = t.d.new_job(opencode("j2")).await.unwrap_err();
    assert_eq!(e.code, "model_required");
    // an agent's snapshot is checked the same way
    t.d.create_agent(agent("writer", "opencode", Some("work")))
        .await
        .unwrap();
    let e =
        t.d.new_agent_job("writer", new_req(&repo, "j3"))
            .await
            .unwrap_err();
    assert_eq!(e.code, "model_required");
    let mut r = opencode("j4");
    r.model = Some("m1".into());
    assert_eq!(t.d.new_job(r).await.unwrap().model.as_deref(), Some("m1"));
    // Claude Code does not need one.
    t.d.new_job(new_req(&repo, "j5")).await.unwrap();
}

#[tokio::test]
async fn a_keyless_ollama_connection_runs_opencode_only_with_a_model() {
    let (t, repo) = job_setup().await;
    let connection = serde_json::from_value(serde_json::json!({"provider": "ollama"})).unwrap();
    t.d.create_provider("local", connection).await.unwrap();
    let opencode = |name: &str| {
        let mut r = new_req(&repo, name);
        r.runtime = Some("opencode".into());
        r.provider = Some("local".into());
        r
    };
    assert_eq!(
        t.d.new_job(opencode("j1")).await.unwrap_err().code,
        "model_required"
    );
    let mut r = opencode("j2");
    r.model = Some("m1".into());
    let j = t.d.new_job(r).await.unwrap();
    let call = started(&t, "j2").await;
    assert!(call.contains("xherd/m1"), "{call}");
    let file = t.ws.join(".xherd-providers").join(format!("{}.env", j.id));
    let text = std::fs::read_to_string(file).unwrap();
    assert!(
        text.contains("\"baseURL\":\"http://localhost:11434/v1\""),
        "{text}"
    );
}

#[tokio::test]
async fn a_model_the_connection_needs_cannot_be_removed() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut r = new_req(&repo, "j1");
    r.runtime = Some("opencode".into());
    r.provider = Some("work".into());
    r.model = Some("m1".into());
    t.d.new_job(r).await.unwrap();
    // the connection of an agent's job is the agent's
    let mut def = agent("writer", "opencode", Some("work"));
    def.models.insert("opencode".into(), "m1".into());
    t.d.create_agent(def).await.unwrap();
    t.d.new_agent_job("writer", new_req(&repo, "j2"))
        .await
        .unwrap();
    for job in ["j1", "j2"] {
        let e = t.d.set_model(job, None).await.unwrap_err();
        assert_eq!(e.code, "model_required", "{job}");
        t.d.set_model(job, Some("m2")).await.unwrap();
    }
    // Claude Code needs none.
    let mut r = new_req(&repo, "j3");
    r.provider = Some("work".into());
    r.model = Some("m1".into());
    t.d.new_job(r).await.unwrap();
    assert_eq!(t.d.set_model("j3", None).await.unwrap().model, None);
}

#[tokio::test]
async fn a_job_saved_as_an_agent_keeps_its_connection() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut r = new_req(&repo, "j1");
    r.runtime = Some("opencode".into());
    r.provider = Some("work".into());
    r.model = Some("m1".into());
    t.d.new_job(r).await.unwrap();
    t.d.save_as_agent("j1", agent("writer", "opencode", None), false)
        .await
        .unwrap();
    // Only a job that still has the connection needs a model.
    let e = t.d.set_model("j1", None).await.unwrap_err();
    assert_eq!(e.code, "model_required");
}

#[tokio::test]
async fn an_acp_job_takes_no_provider_on_its_next_session() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let spec = repo.path().join(".xherd/spec");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(
        spec.join("memory.md"),
        "## State\n## Decisions\n## Code map\n## Watch out\n",
    )
    .unwrap();
    std::fs::write(spec.join("spec.md"), "# Spec\n").unwrap();
    // opencode needs a model for this connection, but over ACP it takes none.
    let mut a = xherd_core::job::Job::new("acp", 1);
    a.driver = xherd_core::job::Driver::Acp;
    a.runtime = Some("opencode".into());
    a.provider = Some("work".into());
    a.launch = Some(vec!["rt".into()]);
    a.workdir = Some(repo.path().to_string_lossy().into_owned());
    a.pack = Some("xherd".into());
    a.flow = Some("feature".into());
    a.base = Some("main".into());
    let a = t.d.create_job(a).await.unwrap();
    started(&t, "acp").await;
    let gate = serde_json::from_value(serde_json::json!({
        "id": "c1", "jobId": a.id, "cmd": "gate.open", "args": {"stage": "spec"}, "at": 1
    }))
    .unwrap();
    t.d.xap(gate).await.unwrap();
    t.d.report(xherd_core::report::Report {
        id: "stop".into(),
        job_id: a.id.clone(),
        event: xherd_core::report::ReportEvent::Stop,
        payload: serde_json::Value::Null,
        seq: 1,
        at: 0,
    })
    .await;
    t.d.action(
        "acp",
        UserAction::Approve {
            reason: None,
            expect: Default::default(),
            message: None,
        },
    )
    .await
    .unwrap();
    // Not behind the provider's launcher, which would start with `sh`.
    let calls = t.fake.calls();
    assert!(
        calls.iter().any(|c| c.starts_with("respawn acp rt")),
        "{calls:?}"
    );
}

#[tokio::test]
async fn an_acp_job_leaves_no_env_file_when_its_usage_is_measured() {
    let marker = tempfile::tempdir().unwrap();
    let exported = marker.path().join("exported");
    // A fake export: it only says that it ran, after the launcher if any.
    let export = serde_json::json!([
        "sh",
        "-c",
        format!("touch '{}'", exported.display()),
        "{session}"
    ]);
    let (t, repo) = job_setup_with(|o| {
        let rt = o
            .builtin_plugins
            .iter_mut()
            .find(|m| m.name == "opencode")
            .unwrap();
        rt.data.get_mut("terminal").unwrap()["resume"]["export"] = export;
    })
    .await;
    connect(&t, "work").await;
    let mut a = xherd_core::job::Job::new("acp", 1);
    a.driver = xherd_core::job::Driver::Acp;
    a.runtime = Some("opencode".into());
    a.provider = Some("work".into());
    a.model = Some("m".into());
    a.launch = Some(vec!["rt".into()]);
    a.workdir = Some(repo.path().to_string_lossy().into_owned());
    let a = t.d.create_job(a).await.unwrap();
    started(&t, "acp").await;
    for (seq, event) in [
        (1, xherd_core::report::ReportEvent::SessionStart),
        (2, xherd_core::report::ReportEvent::Stop),
    ] {
        t.d.report(xherd_core::report::Report {
            id: format!("r{seq}"),
            job_id: a.id.clone(),
            event,
            payload: serde_json::json!({"session_id": "s1"}),
            seq,
            at: 0,
        })
        .await;
    }
    for _ in 0..300 {
        if exported.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(exported.exists(), "usage was never measured");
    let env = t.ws.join(format!(".xherd-providers/{}.env", a.id));
    assert!(!env.exists());
}

#[tokio::test]
async fn a_changed_model_on_an_agents_job_reaches_the_next_session() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    let mut def = agent("writer", "opencode", Some("work"));
    def.models.insert("opencode".into(), "m1".into());
    t.d.create_agent(def).await.unwrap();
    let mut r = new_req(&repo, "j1");
    r.flow = Some("feature".into());
    let j = t.d.new_agent_job("writer", r).await.unwrap();
    assert!(started(&t, "j1").await.contains("xherd/m1"));
    t.d.set_model("j1", Some("m2")).await.unwrap();

    let spec = std::path::Path::new(j.workdir.as_deref().unwrap()).join(".xherd/spec");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(
        spec.join("memory.md"),
        "## State\n## Decisions\n## Code map\n## Watch out\n",
    )
    .unwrap();
    std::fs::write(spec.join("spec.md"), "# Spec\n").unwrap();
    let gate = serde_json::from_value(serde_json::json!({
        "id": "c1", "jobId": j.id, "cmd": "gate.open", "args": {"stage": "spec"}, "at": 1
    }))
    .unwrap();
    t.d.xap(gate).await.unwrap();
    t.d.report(xherd_core::report::Report {
        id: "stop".into(),
        job_id: j.id.clone(),
        event: xherd_core::report::ReportEvent::Stop,
        payload: serde_json::Value::Null,
        seq: 1,
        at: 0,
    })
    .await;
    t.d.action(
        "j1",
        UserAction::Approve {
            reason: None,
            expect: Default::default(),
            message: None,
        },
    )
    .await
    .unwrap();
    let calls = t.fake.calls();
    let next = calls
        .iter()
        .find(|c| c.starts_with("respawn j1 "))
        .unwrap_or_else(|| panic!("no respawn: {calls:?}"));
    assert!(next.contains("--model xherd/m2"), "{next}");
}

#[tokio::test]
async fn a_job_without_a_provider_starts_as_before_and_leaves_no_env_file() {
    let (t, repo) = job_setup().await;
    let j = t.d.new_job(new_req(&repo, "j1")).await.unwrap();
    let call = started(&t, "j1").await;
    assert!(!call.contains(" sh -c "), "{call}");
    assert!(
        !t.ws
            .join(".xherd-providers")
            .join(format!("{}.env", j.id))
            .exists()
    );
}

#[tokio::test]
async fn an_unavailable_connection_refuses_the_spawn_without_a_value_in_the_error() {
    let (t, repo) = job_setup().await;
    connect(&t, "work").await;
    // The key is cleared after the job's choice was checked: the spawn fails.
    let mut r = new_req(&repo, "j1");
    r.provider = Some("work".into());
    t.d.update_provider(
        "work",
        ProviderInput {
            secrets: BTreeMap::from([("apiKey".to_string(), String::new())]),
            ..input(None)
        },
    )
    .await
    .unwrap();
    let j = t.d.new_job(r).await.unwrap();
    let mut failed = None;
    for _ in 0..300 {
        let ev = t.d.store.events(&j.id, 1000).await.unwrap();
        if let Some(e) = ev.into_iter().find(|e| e.kind == "start-failed") {
            failed = Some(e);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let e = failed.expect("the spawn was refused");
    assert!(e.payload.unwrap().to_string().contains("work"));
    assert!(t.fake.calls().iter().all(|c| !c.starts_with("start j1 ")));
    assert!(
        !t.ws
            .join(".xherd-providers")
            .join(format!("{}.env", j.id))
            .exists()
    );
}

#[tokio::test]
async fn a_changed_key_applies_at_the_next_spawn_and_stale_files_go_at_start() {
    let t = setup().await;
    let dir = t.ws.join(".xherd-providers");
    let env = t.d.provider_env();
    connect(&t, "work").await;
    let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let one = env
        .wrap("jobx", Some("work"), "claude-code", None, argv(&["claude"]))
        .await
        .unwrap();
    assert_eq!(
        &one[..3],
        &argv(&["sh", "-c", r#"set -a; . "$1"; shift; exec "$@""#])[..]
    );
    assert_eq!(one.last().unwrap(), "claude");
    assert!(
        std::fs::read_to_string(dir.join("jobx.env"))
            .unwrap()
            .contains(SENTINEL)
    );
    t.d.update_provider(
        "work",
        ProviderInput {
            secrets: BTreeMap::from([("apiKey".to_string(), "sk-second".to_string())]),
            ..input(None)
        },
    )
    .await
    .unwrap();
    env.wrap("jobx", Some("work"), "claude-code", None, argv(&["claude"]))
        .await
        .unwrap();
    let text = std::fs::read_to_string(dir.join("jobx.env")).unwrap();
    assert!(text.contains("sk-second") && !text.contains(SENTINEL));
    // No connection any more: the file goes and the argv is untouched.
    let plain = env
        .wrap("jobx", None, "claude-code", None, argv(&["claude"]))
        .await
        .unwrap();
    assert_eq!(plain, argv(&["claude"]));
    assert!(!dir.join("jobx.env").exists());
    // A file of no known job is swept at the next start.
    std::fs::write(dir.join("ghost.env"), "A='b'\n").unwrap();
    t.d.sweep_provider_files().await;
    assert!(!dir.join("ghost.env").exists());
}

// ---- the env for TODO checks (T08, R8) ----

/// A daemon whose runtime check answers `met` when the key is in its env.
async fn check_setup() -> T {
    let script = r#"if env | grep -q sk-sentinel; then
  echo 'XHERD_RESULT {"met": true, "summary": "key seen"}'
else
  echo 'XHERD_RESULT {"met": false, "summary": "no key"}'
fi"#;
    check_setup_with(script, |_| {}).await
}

/// A daemon whose runtime check runs `script`, with its argv after `$0`.
async fn check_setup_with(script: &str, tweak: impl FnOnce(&mut Options)) -> T {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();
    let fake = Arc::new(FakeDriver::default());
    let mut o = Options::new(fake.clone(), Arc::new(SystemClock));
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data["terminal"]["check"]["argv"] =
        serde_json::json!(["sh", "-c", script, "sh", "{prompt}", "{system}"]);
    tweak(&mut o);
    let d = Daemon::start(paths, o).await.unwrap();
    let wsp = ws.path().to_path_buf();
    std::mem::forget(ws);
    T {
        home,
        ws: wsp,
        fake,
        d,
    }
}

/// Run one check of a new TODO and return its last check.
async fn checked(t: &T) -> xherd_core::todo::LastCheck {
    checked_with(t, None).await
}

async fn checked_with(t: &T, model: Option<&str>) -> xherd_core::todo::LastCheck {
    use xherd_core::todo::TodoStatus;
    let todo =
        t.d.create_todo(xherd_daemon::todos::TodoInput {
            title: "t".into(),
            note: None,
            due: t.d.clock.now() + 3_600_000,
            repeat_minutes: Some(10),
            condition: Some("anything".into()),
            model: model.map(Into::into),
        })
        .await
        .unwrap();
    t.d.check_todo(&todo.id).await.unwrap();
    for _ in 0..300 {
        let list = t.d.todos().await.unwrap();
        let cur = list.iter().find(|x| x.id == todo.id).unwrap();
        if cur.status != TodoStatus::Checking {
            return cur.last_check.clone().expect("a check result");
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the check never ended");
}

fn check_files(t: &T) -> usize {
    std::fs::read_dir(t.ws.join(".xherd-providers"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("check-"))
        .count()
}

#[tokio::test]
async fn a_check_runs_with_the_default_provider_and_leaves_no_env_file() {
    use xherd_core::todo::CheckOutcome;
    let t = check_setup().await;
    let no_default = checked(&t).await;
    assert_eq!(
        no_default.outcome,
        CheckOutcome::NotMet,
        "no provider: no key"
    );
    connect(&t, "work").await;
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    let c = checked(&t).await;
    assert_eq!(c.outcome, CheckOutcome::Met, "{c:?}");
    assert_eq!(check_files(&t), 0, "the temporary file is removed");
}

#[tokio::test]
async fn a_check_with_an_unavailable_default_fails_without_a_value() {
    use xherd_core::todo::CheckOutcome;
    let t = check_setup().await;
    connect(&t, "work").await;
    t.d.save_config(ConfigPatch {
        default_provider: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    t.d.update_provider(
        "work",
        ProviderInput {
            secrets: BTreeMap::from([("apiKey".to_string(), String::new())]),
            ..input(None)
        },
    )
    .await
    .unwrap();
    let c = checked(&t).await;
    assert_eq!(c.outcome, CheckOutcome::Failed, "{c:?}");
    let summary = c.summary.unwrap();
    assert!(summary.contains("work"), "{summary}");
    assert!(!summary.contains(SENTINEL));
    assert_eq!(check_files(&t), 0);
}

// ---- provider arguments and model name at every spawn (R1, R5) ----

/// A provider that gives Claude Code an argument and its own model name.
fn fixture_provider(o: &mut Options) {
    let manifest = r#"{"name": "fixture", "kind": "provider", "version": "0.1.0", "data": {
        "fields": [{"id": "baseUrl", "label": "URL", "url": true}],
        "runtimes": {"claude-code": {"args": ["--endpoint", "{baseUrl}"], "model": "fix/{model}"}}
    }}"#;
    o.builtin_plugins
        .push(xherd_plugin::Manifest::parse(manifest).unwrap());
}

async fn connect_fixture(t: &T) {
    t.d.create_provider(
        "fix",
        ProviderInput {
            provider: "fixture".into(),
            ..input(None)
        },
    )
    .await
    .unwrap();
}

const ENDPOINT: &str = "--endpoint https://llm.example.com";

#[tokio::test]
async fn the_arguments_and_model_name_reach_the_launch_and_the_resume() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    std::fs::write(projects.join("p/s1.jsonl"), "{}\n").unwrap();
    let (t, repo) = job_setup_with(|o| {
        fixture_provider(o);
        let rt = o
            .builtin_plugins
            .iter_mut()
            .find(|m| m.name == "claude-code")
            .unwrap();
        rt.data["terminal"]["resume"]["transcripts"] = projects.to_string_lossy().into();
    })
    .await;
    connect_fixture(&t).await;
    let mut r = new_req(&repo, "j1");
    r.provider = Some("fix".into());
    r.model = Some("m1".into());
    let j = t.d.new_job(r).await.unwrap();
    let call = started(&t, "j1").await;
    assert!(call.contains("--model fix/m1"), "{call}");
    assert!(call.ends_with(ENDPOINT), "{call}");
    // The job keeps the model as chosen: the name is applied at each spawn.
    assert_eq!(j.model.as_deref(), Some("m1"));

    t.d.report(xherd_core::report::Report {
        id: "r1".into(),
        job_id: j.id.clone(),
        event: xherd_core::report::ReportEvent::SessionStart,
        payload: serde_json::json!({"session_id": "s1"}),
        seq: 1,
        at: 0,
    })
    .await;
    for _ in 0..300 {
        let now = t.d.action(&j.id, UserAction::Get).await.unwrap();
        if now.session.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    t.fake.alive.lock().unwrap().clear();
    t.d.reconcile().await;
    let mut resumed = None;
    for _ in 0..300 {
        resumed = t
            .fake
            .calls()
            .into_iter()
            .find(|c| c.starts_with("start j1 ") && c.contains("--resume s1"));
        if resumed.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let resumed = resumed.unwrap_or_else(|| panic!("no resume: {:?}", t.fake.calls()));
    assert!(resumed.contains("--model fix/m1"), "{resumed}");
    assert!(resumed.contains(ENDPOINT), "{resumed}");
}

#[tokio::test]
async fn a_check_gets_the_arguments_and_model_name() {
    use xherd_core::todo::CheckOutcome;
    let script = r#"case "$*" in
  *"--model fix/m1 --endpoint https://llm.example.com")
    echo 'XHERD_RESULT {"met": true, "summary": "args seen"}' ;;
  *) echo 'XHERD_RESULT {"met": false, "summary": "no args"}' ;;
esac"#;
    let t = check_setup_with(script, fixture_provider).await;
    connect_fixture(&t).await;
    t.d.save_config(ConfigPatch {
        default_provider: Some("fix".into()),
        ..Default::default()
    })
    .unwrap();
    let c = checked_with(&t, Some("m1")).await;
    assert_eq!(c.outcome, CheckOutcome::Met, "{c:?}");
}

// ---- test a connection and list its models (R-1519..R-1521) ----

/// An HTTP server on 127.0.0.1 that answers by path (404 for the others) and
/// keeps the head of each request.
struct Fake {
    url: String,
    seen: Arc<std::sync::Mutex<Vec<String>>>,
}

fn fake_server(routes: &[(&str, u16, String)]) -> Fake {
    use std::io::{BufRead, BufReader, Write};
    let routes: BTreeMap<String, (u16, String)> = routes
        .iter()
        .map(|(p, c, b)| (p.to_string(), (*c, b.clone())))
        .collect();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let path = head.split_whitespace().nth(1).unwrap_or_default();
            let (code, body) = routes
                .get(path)
                .cloned()
                .unwrap_or((404, "no such page".into()));
            log.lock().unwrap().push(head.clone());
            // A client that stops reading a large body closes the socket.
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nLocation: /elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Fake { url, seen }
}

impl Fake {
    fn paths(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .map(|h| h.split_whitespace().nth(1).unwrap_or_default().to_string())
            .collect()
    }
}

/// Connection `name` of `provider` pointing at `url`, with the sentinel key.
async fn connect_to(t: &T, name: &str, provider: &str, url: &str) {
    let i = ProviderInput {
        provider: provider.into(),
        values: BTreeMap::from([("baseUrl".into(), url.to_string())]),
        ..input(Some(SENTINEL))
    };
    t.d.create_provider(name, i).await.unwrap();
}

fn ids(list: &[&str]) -> String {
    let data: Vec<_> = list
        .iter()
        .map(|id| serde_json::json!({"id": id}))
        .collect();
    serde_json::json!({ "data": data }).to_string()
}

#[tokio::test]
async fn a_test_tells_what_the_provider_answered() {
    use xherd_daemon::provider_check::ProviderStatus::*;
    let t = setup().await;
    // The answer echoes the key: none of it may come back.
    let echo = format!(r#"{{"error": "bad key {SENTINEL}"}}"#);
    for (i, (code, body, status)) in [
        (200, "{}".to_string(), Ok),
        (401, echo.clone(), KeyRefused),
        (403, echo.clone(), KeyRefused),
        (404, echo.clone(), Unexpected),
        (500, echo.clone(), Unexpected),
        (302, echo.clone(), Unexpected),
        (200, "[]".to_string(), Unexpected),
        (200, format!("<html>{SENTINEL}"), Unexpected),
    ]
    .into_iter()
    .enumerate()
    {
        let fake = fake_server(&[("/v1/key", code, body), ("/elsewhere", 200, "{}".into())]);
        let name = format!("c{i}");
        connect_to(&t, &name, "openrouter", &fake.url).await;
        let r = t.d.test_provider(&name).await.unwrap();
        assert_eq!(r.status, status, "{code}: {r:?}");
        assert_eq!(r.http_status, (status != Ok).then_some(code));
        assert!(!serde_json::to_string(&r).unwrap().contains(SENTINEL));
        assert_eq!(fake.paths(), ["/v1/key"], "one request, no redirect");
        let head = fake.seen.lock().unwrap()[0].to_lowercase();
        assert!(head.starts_with("get "), "{head}");
        assert!(head.contains(&format!("authorization: bearer {SENTINEL}")));
    }
}

#[tokio::test]
async fn a_server_that_is_not_there_is_unreachable() {
    use xherd_daemon::provider_check::ProviderStatus;
    let t = setup().await;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    connect_to(&t, "work", "openrouter", &url).await;
    let r = t.d.test_provider("work").await.unwrap();
    assert_eq!(r.status, ProviderStatus::Unreachable);
    assert_eq!(r.http_status, None);
    let m = t.d.provider_models("work", None).await.unwrap();
    assert_eq!(m.status, ProviderStatus::Unreachable);
    assert!(m.models.is_empty());
    let all = serde_json::to_string(&(r, m)).unwrap();
    assert!(!all.contains(SENTINEL));
}

#[tokio::test]
async fn models_are_merged_from_the_requests_that_have_a_list() {
    use xherd_daemon::provider_check::ProviderStatus;
    let t = setup().await;
    // Both answer: merged in order, no duplicate, a bad name is dropped.
    let both = fake_server(&[
        ("/v1/models", 200, ids(&["a", "b", "bad name"])),
        ("/models", 200, ids(&["b", "c"])),
    ]);
    connect_to(&t, "both", "custom-provider", &both.url).await;
    let m = t.d.provider_models("both", None).await.unwrap();
    assert_eq!(m.status, ProviderStatus::Ok);
    assert_eq!(
        (m.models, m.dropped),
        (vec!["a".into(), "b".into(), "c".into()], 1)
    );
    // The first is not there (a 404, or a page that is not a list).
    for (i, first) in [404, 200].into_iter().enumerate() {
        let one = fake_server(&[
            ("/v1/models", first, "<html>".into()),
            ("/models", 200, ids(&["c"])),
        ]);
        let name = format!("one{i}");
        connect_to(&t, &name, "custom-provider", &one.url).await;
        let m = t.d.provider_models(&name, None).await.unwrap();
        assert_eq!(m.models, ["c"], "{first}");
        let r = t.d.test_provider(&name).await.unwrap();
        assert_eq!(r.status, ProviderStatus::Ok);
    }
    // None is there, or a later one fails.
    let none = fake_server(&[]);
    connect_to(&t, "none", "custom-provider", &none.url).await;
    let r = t.d.test_provider("none").await.unwrap();
    assert_eq!(
        (r.status, r.http_status),
        (ProviderStatus::Unexpected, Some(404))
    );
    assert_eq!(none.paths(), ["/v1/models", "/models"]);
    let late = fake_server(&[
        ("/v1/models", 200, ids(&["a"])),
        ("/models", 401, "".into()),
    ]);
    connect_to(&t, "late", "custom-provider", &late.url).await;
    let m = t.d.provider_models("late", None).await.unwrap();
    assert_eq!(m.status, ProviderStatus::KeyRefused);
    assert!(m.models.is_empty());
    // A test is done at the first list: the request after it is not sent.
    assert_eq!(late.paths(), ["/v1/models", "/models"]);
    let r = t.d.test_provider("late").await.unwrap();
    assert_eq!(r.status, ProviderStatus::Ok);
    assert_eq!(late.paths()[2..], ["/v1/models"]);
}

#[tokio::test]
async fn listed_ids_are_named_for_the_runtime_and_limited() {
    use xherd_daemon::provider_check::ProviderStatus;
    let t = setup().await;
    let many: Vec<String> = (0..2003).map(|i| format!("v/m{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let fake = fake_server(&[("/v1/models", 200, ids(&many))]);
    connect_to(&t, "work", "openrouter", &fake.url).await;
    let m = t.d.provider_models("work", Some("opencode")).await.unwrap();
    assert_eq!((m.models.len(), m.dropped), (2000, 3));
    assert_eq!(m.models[0], "openrouter/v/m0");
    let m = t.d.provider_models("work", None).await.unwrap();
    assert_eq!(m.models[0], "v/m0");

    let huge = format!(r#"{{"data": [], "x": "{}"}}"#, "x".repeat(9 * 1024 * 1024));
    let fake = fake_server(&[("/v1/models", 200, huge)]);
    connect_to(&t, "huge", "openrouter", &fake.url).await;
    let m = t.d.provider_models("huge", None).await.unwrap();
    assert_eq!(m.status, ProviderStatus::Unexpected);
}

#[tokio::test]
async fn a_connection_that_cannot_be_tested_makes_no_request() {
    use xherd_daemon::provider_check::ProviderStatus;
    let (t, _repo) = job_setup_with(fixture_provider).await;
    let fake = fake_server(&[]);
    assert_eq!(
        t.d.test_provider("ghost").await.unwrap_err().code,
        "unknown_provider"
    );
    connect_fixture(&t).await;
    let r = t.d.test_provider("fix").await.unwrap();
    assert_eq!(r.status, ProviderStatus::Unsupported);
    let m = t.d.provider_models("fix", None).await.unwrap();
    assert_eq!(m.status, ProviderStatus::Unsupported);

    connect_to(&t, "work", "openrouter", &fake.url).await;
    assert_eq!(
        t.d.provider_models("work", Some("pi"))
            .await
            .unwrap_err()
            .code,
        "provider_unsupported"
    );
    let cleared = ProviderInput {
        provider: "openrouter".into(),
        values: BTreeMap::from([("baseUrl".into(), fake.url.clone())]),
        ..input(Some(""))
    };
    t.d.update_provider("work", cleared).await.unwrap();
    let e = t.d.test_provider("work").await.unwrap_err();
    assert_eq!(e.code, "provider_unavailable");
    t.d.save_config(ConfigPatch {
        disabled_plugins: Some(vec!["openrouter".into()]),
        ..Default::default()
    })
    .unwrap();
    let e = t.d.provider_models("work", None).await.unwrap_err();
    assert_eq!(e.code, "provider_unavailable");
    assert!(fake.paths().is_empty());
}
