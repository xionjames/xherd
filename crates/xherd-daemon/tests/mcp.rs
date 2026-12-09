//! A job's pre-approved MCP tools in the runtime's settings file (#292):
//! written at each session start, only in `edits`/`auto`, only for a runtime
//! that declares `mcpAllow`, and without touching the user's own entries.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use xherd_core::paths::Paths;
use xherd_core::permission::PermissionMode;
use xherd_core::profile::Profile;
use xherd_core::{Job, Status};
use xherd_daemon::*;

struct T {
    _dir: tempfile::TempDir,
    d: Daemon,
    wt: PathBuf,
}

impl T {
    fn settings(&self) -> Value {
        let text = std::fs::read_to_string(self.wt.join(".claude/settings.local.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn allow(&self) -> Vec<String> {
        self.settings()
            .pointer("/permissions/allow")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    }

    async fn job(&self) -> Job {
        self.d.action("SC-1", UserAction::Get).await.unwrap()
    }

    /// A new session: pause, then resume (each start rewrites the list).
    async fn restart(&self) {
        self.d.action("SC-1", UserAction::Pause).await.unwrap();
        wait_status(&self.d, Status::Paused).await;
        self.d.action("SC-1", UserAction::Resume).await.unwrap();
        wait_status(&self.d, Status::Running).await;
    }
}

async fn wait_status(d: &Daemon, want: Status) {
    for _ in 0..400 {
        if d.action("SC-1", UserAction::Get).await.unwrap().status == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never {want}");
}

fn job_agent(id: &str, runtime: &str, tools: &[&str]) -> xherd_core::agent_def::JobAgent {
    serde_json::from_value(json!({
        "id": id, "name": id, "version": 1, "runtime": runtime, "mcpTools": tools,
    }))
    .unwrap()
}

fn profile(mode: Option<PermissionMode>, tools: &[&str]) -> Profile {
    Profile {
        id: "pr1".into(),
        name: "prof".into(),
        permission_mode: mode,
        mcp_tools: tools.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

/// A job on `runtime` with agent `a1` (`agent_tools`), mode `mode`, the
/// settings file holding `user_file`, started once.
async fn start(
    runtime: &str,
    mode: PermissionMode,
    agent_tools: &[&str],
    prof: Option<Profile>,
    user_file: &str,
    tweak: impl FnOnce(&mut Job),
) -> T {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    paths.ensure().unwrap();
    xherd_core::config::Config::default()
        .save(&paths.config())
        .unwrap();
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(wt.join(".claude")).unwrap();
    std::fs::create_dir_all(wt.join(".xherd")).unwrap();
    std::fs::write(wt.join(".claude/settings.local.json"), user_file).unwrap();
    let drv = Arc::new(FakeDriver::default());
    let d = Daemon::start(
        paths,
        Options::new(drv, Arc::new(ManualClock::new(1_000_000))),
    )
    .await
    .unwrap();
    let mut j = Job::new("SC-1", 1);
    j.workdir = Some(wt.to_string_lossy().into());
    j.launch = Some(vec!["fake-runtime".into()]);
    j.runtime = Some(runtime.into());
    j.permission_mode = Some(mode);
    let a = job_agent("a1", runtime, agent_tools);
    j.agents.insert(a.id.clone(), a);
    j.current_agent = Some("a1".into());
    if let Some(p) = prof {
        d.store.put_profile(&p).await.unwrap();
        j.profile = Some(p.id);
    }
    tweak(&mut j);
    d.create_job(j).await.unwrap();
    wait_status(&d, Status::Running).await;
    T { _dir: dir, d, wt }
}

const USER: &str = r#"{"permissions":{"allow":["Bash(ls)","mcp__mine__tool"]}}"#;

#[tokio::test]
async fn the_agents_and_the_profiles_tools_are_allowed_under_edits_and_auto() {
    for mode in [PermissionMode::Edits, PermissionMode::Auto] {
        let t = start(
            "claude-code",
            mode,
            &["mcp__canva__export", "mcp__shared__x"],
            Some(profile(None, &["mcp__shared__x", "mcp__gh__issue"])),
            USER,
            |_| {},
        )
        .await;
        assert_eq!(
            t.allow(),
            [
                "Bash(ls)",
                "mcp__mine__tool",
                "mcp__canva__export",
                "mcp__gh__issue",
                "mcp__shared__x"
            ],
            "{mode}"
        );
        assert_eq!(t.job().await.mcp_warning, None);
    }
}

#[tokio::test]
async fn nothing_is_written_under_ask() {
    let t = start(
        "claude-code",
        PermissionMode::Ask,
        &["mcp__canva__export"],
        None,
        USER,
        |_| {},
    )
    .await;
    assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool"]);
    assert_eq!(t.job().await.mcp_warning, None);
}

#[tokio::test]
async fn a_profile_ceiling_that_lowers_auto_to_ask_leaves_none() {
    // The resolved mode of a job created through the profile is `ask`.
    let t = start(
        "claude-code",
        PermissionMode::Ask,
        &[],
        Some(profile(Some(PermissionMode::Ask), &["mcp__gh__issue"])),
        USER,
        |_| {},
    )
    .await;
    assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool"]);
}

#[tokio::test]
async fn set_mode_to_ask_then_a_new_start_removes_them_and_keeps_the_users() {
    let t = start(
        "claude-code",
        PermissionMode::Edits,
        &["mcp__canva__export"],
        None,
        USER,
        |_| {},
    )
    .await;
    assert!(t.allow().contains(&"mcp__canva__export".to_string()));
    t.d.action(
        "SC-1",
        UserAction::SetMode {
            mode: PermissionMode::Ask,
            launch: vec!["fake-runtime".into()],
        },
    )
    .await
    .unwrap();
    // A live session keeps its list until the next start.
    assert!(t.allow().contains(&"mcp__canva__export".to_string()));
    t.restart().await;
    assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool"]);
}

#[tokio::test]
async fn a_changed_list_swaps_at_the_next_start() {
    let t = start(
        "claude-code",
        PermissionMode::Edits,
        &[],
        Some(profile(None, &["mcp__gh__issue"])),
        USER,
        |_| {},
    )
    .await;
    assert!(t.allow().contains(&"mcp__gh__issue".to_string()));
    t.d.store
        .put_profile(&profile(None, &["mcp__canva__export"]))
        .await
        .unwrap();
    t.restart().await;
    assert_eq!(
        t.allow(),
        ["Bash(ls)", "mcp__mine__tool", "mcp__canva__export"]
    );
}

#[tokio::test]
async fn the_stage_agent_that_starts_the_session_decides_the_list() {
    let t = start(
        "claude-code",
        PermissionMode::Edits,
        &["mcp__first__a"],
        None,
        USER,
        |j| {
            let b = job_agent("b1", "claude-code", &["mcp__second__b"]);
            j.agents.insert(b.id.clone(), b);
            j.stage = Some("design".into());
            j.stage_agents.insert(
                "design".into(),
                xherd_core::agent_def::StageAgent {
                    agent: "b1".into(),
                    human: false,
                },
            );
        },
    )
    .await;
    assert_eq!(t.job().await.current_agent.as_deref(), Some("b1"));
    assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool", "mcp__second__b"]);
}

#[tokio::test]
async fn a_runtime_without_mcp_allow_writes_nothing_and_warns() {
    for rt in ["opencode", "codex"] {
        let t = start(
            rt,
            PermissionMode::Edits,
            &["mcp__canva__export"],
            None,
            USER,
            |_| {},
        )
        .await;
        assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool"], "{rt}");
        let w = t.job().await.mcp_warning.unwrap_or_default();
        assert!(w.contains(rt) && w.contains("mcpTools"), "{rt}: {w}");
        assert!(!t.wt.join(".xherd/mcp-allow.json").exists());
    }
}

#[tokio::test]
async fn a_name_the_user_already_allowed_is_not_removed_later() {
    let t = start(
        "claude-code",
        PermissionMode::Edits,
        &["mcp__mine__tool", "mcp__canva__export"],
        None,
        USER,
        |_| {},
    )
    .await;
    assert_eq!(
        t.allow(),
        ["Bash(ls)", "mcp__mine__tool", "mcp__canva__export"]
    );
    t.d.action(
        "SC-1",
        UserAction::SetMode {
            mode: PermissionMode::Ask,
            launch: vec!["fake-runtime".into()],
        },
    )
    .await
    .unwrap();
    t.restart().await;
    assert_eq!(t.allow(), ["Bash(ls)", "mcp__mine__tool"]);
}

#[tokio::test]
async fn an_unreadable_settings_file_warns_and_the_job_still_starts() {
    let t = start(
        "claude-code",
        PermissionMode::Edits,
        &["mcp__canva__export"],
        None,
        "{ not json",
        |_| {},
    )
    .await;
    let w = t.job().await.mcp_warning.unwrap_or_default();
    assert!(w.contains("not valid JSON"), "{w}");
}
