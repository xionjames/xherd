//! `Daemon::new_job` against a real temp git repo (R-001..R-005c).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use xherd_core::new::NewJob;
use xherd_core::paths::Paths;
use xherd_core::{Job, Status};
use xherd_daemon::settings::ConfigPatch;
use xherd_daemon::*;

struct T {
    home: tempfile::TempDir,
    ws: tempfile::TempDir,
    repo: tempfile::TempDir,
    d: Daemon,
    fake: Arc<FakeDriver>,
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
}

async fn setup() -> T {
    setup_with(|_| {}).await
}

async fn setup_with(f: impl FnOnce(&mut Options)) -> T {
    setup_seeded(|_| {}, f).await
}

/// `seed` puts files in the data root before the daemon starts.
async fn setup_seeded(seed: impl FnOnce(&Path), f: impl FnOnce(&mut Options)) -> T {
    let home = tempfile::tempdir().unwrap();
    seed(home.path());
    let ws = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    assert!(
        git(repo.path(), &["init", "-q", "-b", "main"])
            .status
            .success()
    );
    assert!(
        git(
            repo.path(),
            &["commit", "-q", "--allow-empty", "-m", "base"]
        )
        .status
        .success()
    );
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        autonomy: xherd_core::autonomy::Autonomy::Ask,
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();
    let fake = Arc::new(FakeDriver::default());
    let mut o = Options::new(fake.clone(), Arc::new(SystemClock));
    // Never the real Claude Code config: a fixture that trusts the workspace.
    let trust = home.path().join("claude.json");
    std::fs::write(&trust, trusting(ws.path())).unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    f(&mut o);
    let d = Daemon::start(paths, o).await.unwrap();
    T {
        home,
        ws,
        repo,
        d,
        fake,
    }
}

fn trusting(dir: &Path) -> String {
    serde_json::json!({"projects": {dir.to_string_lossy(): {"hasTrustDialogAccepted": true}}})
        .to_string()
}

/// An agent named after its ticket key, lower-cased: its branch is the key.
fn req(t: &T, key: &str) -> NewJob {
    NewJob {
        name: key.to_ascii_lowercase(),
        ticket: Some(key.into()),
        ticket_key: None,
        slug: None,
        repo: t.repo.path().to_string_lossy().into_owned(),
        agent: None,
        agents: Default::default(),
        base: None,
        flow: None,
        pack: None,
        prompt: Some("add login".into()),
        autonomy: None,
        permission_mode: None,
        runtime: None,
        driver: None,
        model: None,
        provider: None,
        new_project: None,
        by_device: None,
        files: Vec::new(),
        continues: None,
    }
}

fn repo_name(t: &T) -> String {
    t.repo
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn creates_worktree_and_private_folder() {
    let t = setup().await;
    let mut r = req(&t, "sc-1");
    r.name = "login".into();
    let a: Job = t.d.new_job(r).await.unwrap();
    assert_eq!(
        (a.name.as_str(), a.ticket_key(), a.branch.as_str()),
        ("login", Some("SC-1"), "SC-1-login")
    );
    assert_eq!(
        (a.pack.as_deref(), a.flow.as_deref()),
        (Some("xherd"), Some("feature"))
    );
    assert_eq!(
        a.next_prompt.as_deref(),
        Some("/xherd:feature SC-1 add login")
    );
    assert_eq!(a.base.as_deref(), Some("main"));

    let wt =
        t.ws.path()
            .join("worktrees")
            .join(repo_name(&t))
            .join("login");
    assert_eq!(a.workdir.as_deref(), Some(wt.to_string_lossy().as_ref()));
    let head = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "SC-1-login");
    assert!(
        !git(&wt, &["rev-parse", "--abbrev-ref", "@{u}"])
            .status
            .success(),
        "no upstream (R-004)"
    );

    let j: serde_json::Value =
        serde_json::from_slice(&std::fs::read(wt.join(".xherd/job.json")).unwrap()).unwrap();
    assert_eq!(
        (j["id"].as_str(), j["ticket"]["key"].as_str()),
        (Some(a.id.as_str()), Some("SC-1"))
    );
    assert!(
        std::fs::read_to_string(wt.join(".xherd/instructions.md"))
            .unwrap()
            .contains("SC-1")
    );
    assert!(wt.join(".xherd/spec").is_dir());
    let status = git(&wt, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(
        status.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[tokio::test]
async fn refusals_leave_nothing_behind() {
    let t = setup().await;
    let code = |r: Result<Job, ActionError>| r.unwrap_err().code;

    let mut r = req(&t, "SC-2");
    r.base = Some("nope".into());
    assert_eq!(code(t.d.new_job(r).await), "base_unresolved");
    assert!(
        !t.ws
            .path()
            .join("worktrees")
            .join(repo_name(&t))
            .join("sc-2")
            .exists()
    );
    assert!(
        !git(
            t.repo.path(),
            &["show-ref", "--verify", "--quiet", "refs/heads/SC-2"]
        )
        .status
        .success()
    );

    let mut r = req(&t, "SC-2");
    r.flow = Some("bug".into());
    assert_eq!(code(t.d.new_job(r).await), "unknown_flow");
    let mut r = req(&t, "SC-2");
    r.repo = t.ws.path().to_string_lossy().into_owned();
    assert_eq!(code(t.d.new_job(r).await), "not_a_repo");

    t.d.new_job(req(&t, "SC-2")).await.unwrap();
    assert_eq!(code(t.d.new_job(req(&t, "SC-2")).await), "name_taken");

    assert!(git(t.repo.path(), &["branch", "SC-3"]).status.success());
    assert_eq!(code(t.d.new_job(req(&t, "SC-3")).await), "branch_exists");
}

#[tokio::test]
async fn a_bugfix_agent_starts_with_the_bugfix_command() {
    let t = setup().await;
    let mut r = req(&t, "SC-5");
    r.flow = Some("bugfix".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(
        (a.pack.as_deref(), a.flow.as_deref()),
        (Some("xherd"), Some("bugfix"))
    );
    assert_eq!(
        a.next_prompt.as_deref(),
        Some("/xherd:bugfix SC-5 add login")
    );
}

#[tokio::test]
async fn flow_none_and_origin_base() {
    let t = setup().await;
    // A clone whose origin/HEAD points at main.
    let clone = tempfile::tempdir().unwrap();
    let src = t.repo.path().to_string_lossy().into_owned();
    assert!(
        git(clone.path(), &["clone", "-q", &src, "c"])
            .status
            .success()
    );
    let c = clone.path().join("c");
    assert!(
        git(&c, &["checkout", "-q", "-b", "local-work"])
            .status
            .success()
    );
    let mut r = req(&t, "SC-4");
    r.repo = c.to_string_lossy().into_owned();
    r.flow = Some("none".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("origin/main"));
    assert_eq!((a.pack, a.flow), (None, None));
    assert_eq!(a.next_prompt.as_deref(), Some("add login"));
}

/// A repository given as a path gets its `origin` fetched before the job (R-002).
#[tokio::test]
async fn path_repo_fetches_origin() {
    let t = setup().await;
    let clone = tempfile::tempdir().unwrap();
    let src = t.repo.path().to_string_lossy().into_owned();
    assert!(
        git(clone.path(), &["clone", "-q", &src, "c"])
            .status
            .success()
    );
    let c = clone.path().join("c");
    // The remote moves on after the clone.
    assert!(
        git(
            t.repo.path(),
            &["commit", "-q", "--allow-empty", "-m", "newer"]
        )
        .status
        .success()
    );
    let newest = String::from_utf8(git(t.repo.path(), &["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();

    let mut r = req(&t, "SC-8");
    r.repo = c.to_string_lossy().into_owned();
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("origin/main"));
    let wt = t.ws.path().join("worktrees/c/sc-8");
    let head = String::from_utf8(git(&wt, &["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(head, newest);
}

/// A failed fetch never refuses: resolve warns, the job is created.
#[tokio::test]
async fn path_repo_fetch_failure_is_a_hint() {
    let t = setup().await;
    let clone = tempfile::tempdir().unwrap();
    let src = t.repo.path().to_string_lossy().into_owned();
    assert!(
        git(clone.path(), &["clone", "-q", &src, "c"])
            .status
            .success()
    );
    let c = clone.path().join("c");
    let gone = clone.path().join("gone");
    assert!(
        git(
            &c,
            &["remote", "set-url", "origin", &gone.to_string_lossy()]
        )
        .status
        .success()
    );
    let v = t.d.resolve_repo(&c.to_string_lossy()).await.unwrap();
    assert!(
        v["warning"]
            .as_str()
            .unwrap()
            .starts_with("could not fetch origin")
    );
    let mut r = req(&t, "SC-9");
    r.repo = c.to_string_lossy().into_owned();
    assert!(t.d.new_job(r).await.is_ok());
}

/// No `origin`: nothing to fetch, no warning.
#[tokio::test]
async fn path_repo_without_remote_is_quiet() {
    let t = setup().await;
    let v =
        t.d.resolve_repo(&t.repo.path().to_string_lossy())
            .await
            .unwrap();
    assert!(v["warning"].is_null());
    let a = t.d.new_job(req(&t, "SC-10")).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("main"));
}

fn rev(dir: &Path, r: &str) -> String {
    String::from_utf8(git(dir, &["rev-parse", r]).stdout)
        .unwrap()
        .trim()
        .to_string()
}

/// A clone of the test repo (kept alive by the returned dir), after which
/// the remote gets one more commit that adds `new.txt`.
fn clone_then_remote_moves(t: &T) -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let src = t.repo.path().to_string_lossy().into_owned();
    assert!(
        git(dir.path(), &["clone", "-q", &src, "c"])
            .status
            .success()
    );
    let c = dir.path().join("c");
    std::fs::write(t.repo.path().join("new.txt"), "remote\n").unwrap();
    assert!(git(t.repo.path(), &["add", "new.txt"]).status.success());
    assert!(
        git(t.repo.path(), &["commit", "-q", "-m", "newer"])
            .status
            .success()
    );
    let newest = rev(t.repo.path(), "HEAD");
    (dir, c, newest)
}

/// A plain local base branch that is behind `origin` is fast-forwarded (R-002).
#[tokio::test]
async fn local_base_behind_is_fast_forwarded() {
    let t = setup().await;
    let (_dir, c, newest) = clone_then_remote_moves(&t);
    // `main` is not checked out in the clone.
    assert!(git(&c, &["checkout", "-q", "-b", "other"]).status.success());
    let mut r = req(&t, "SC-11");
    r.repo = c.to_string_lossy().into_owned();
    r.base = Some("main".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("main"));
    assert_eq!(rev(&c, "main"), newest);
    assert_eq!(rev(&t.ws.path().join("worktrees/c/sc-11"), "HEAD"), newest);
}

#[tokio::test]
async fn checked_out_local_base_behind_is_fast_forwarded() {
    let t = setup().await;
    let (_dir, c, newest) = clone_then_remote_moves(&t);
    let mut r = req(&t, "SC-12");
    r.repo = c.to_string_lossy().into_owned();
    r.base = Some("main".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("main"));
    assert_eq!(rev(&c, "HEAD"), newest);
    assert!(c.join("new.txt").exists());
    assert_eq!(rev(&t.ws.path().join("worktrees/c/sc-12"), "HEAD"), newest);
}

/// Diverged: never reset, rebase or merge; the job starts from the local branch.
#[tokio::test]
async fn diverged_local_base_is_left_alone() {
    let t = setup().await;
    let (_dir, c, newest) = clone_then_remote_moves(&t);
    assert!(
        git(&c, &["commit", "-q", "--allow-empty", "-m", "unpushed"])
            .status
            .success()
    );
    let local = rev(&c, "main");
    let mut r = req(&t, "SC-13");
    r.repo = c.to_string_lossy().into_owned();
    r.base = Some("main".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("main"));
    assert_eq!(rev(&c, "main"), local);
    assert_ne!(local, newest);
    assert_eq!(rev(&t.ws.path().join("worktrees/c/sc-13"), "HEAD"), local);
}

/// A dirty file the fast-forward would overwrite: nothing changes, the job is created.
#[tokio::test]
async fn dirty_checked_out_base_is_left_alone() {
    let t = setup().await;
    let (_dir, c, newest) = clone_then_remote_moves(&t);
    let local = rev(&c, "main");
    std::fs::write(c.join("new.txt"), "mine\n").unwrap();
    let mut r = req(&t, "SC-14");
    r.repo = c.to_string_lossy().into_owned();
    r.base = Some("main".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("main"));
    assert_eq!(rev(&c, "main"), local);
    assert_eq!(
        std::fs::read_to_string(c.join("new.txt")).unwrap(),
        "mine\n"
    );
    assert_eq!(rev(&c, "origin/main"), newest);
}

/// A remote base leaves the local branch alone.
#[tokio::test]
async fn remote_base_leaves_local_branch() {
    let t = setup().await;
    let (_dir, c, newest) = clone_then_remote_moves(&t);
    let local = rev(&c, "main");
    let mut r = req(&t, "SC-15");
    r.repo = c.to_string_lossy().into_owned();
    r.base = Some("origin/main".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.base.as_deref(), Some("origin/main"));
    assert_eq!(rev(&c, "main"), local);
    assert_eq!(rev(&t.ws.path().join("worktrees/c/sc-15"), "HEAD"), newest);
}

#[tokio::test]
async fn starts_claude_code_with_hooks() {
    let t = setup().await;
    let wt =
        t.ws.path()
            .join("worktrees")
            .join(repo_name(&t))
            .join("sc-5");
    let a = t.d.new_job(req(&t, "SC-5")).await.unwrap();
    // The default mode (accept edits) is passed explicitly, never the runtime's own default.
    assert_eq!(
        a.launch.as_deref().map(|l| l.join(" ")).as_deref(),
        Some("claude --permission-mode acceptEdits")
    );
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(wt.join(".claude/settings.local.json")).unwrap())
            .unwrap();
    assert_eq!(
        settings["hooks"]["Stop"][0]["hooks"][0]["command"],
        "'xherd' hook stop # xherd"
    );
    // The XAP calls go through plain `xherd`, allowed by name (a variable in
    // the command would make the runtime ask every time).
    let allow = settings["permissions"]["allow"].as_array().unwrap();
    for rule in [
        "Bash(xherd stage *)",
        "Bash(xherd gate *)",
        "Bash(xherd commit *)",
    ] {
        assert!(allow.iter().any(|r| r == rule), "{rule} in {allow:?}");
    }
    assert!(
        allow
            .iter()
            .any(|r| r.as_str().is_some_and(|r| r.starts_with("Read(//")))
    );
    let status = git(&wt, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(status.stdout.is_empty(), "hook file is excluded from git");
    for _ in 0..200 {
        let a = t.d.action("SC-5", UserAction::Get).await.unwrap();
        if a.status == Status::Running {
            assert!(
                t.fake
                    .calls()
                    .contains(&"start sc-5 claude --permission-mode acceptEdits".to_string())
            );
            let ev = t.d.store.events(&a.id, 10).await.unwrap();
            assert!(ev.iter().any(|e| e.kind == "session-started"));
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("agent never started");
}

/// The tool-permission mode (R-002a): from the request, `all` refused
/// outside the container, and changed later for the next start.
#[tokio::test]
async fn permission_mode_from_the_request_and_changed_later() {
    use xherd_core::permission::PermissionMode;
    let t = setup().await;
    let mut r = req(&t, "SC-8");
    r.permission_mode = Some(PermissionMode::All);
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "mode_unavailable");
    let mut r = req(&t, "SC-8");
    r.permission_mode = Some(PermissionMode::Ask);
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.permission_mode, Some(PermissionMode::Ask));
    assert_eq!(
        a.launch.as_deref().map(|l| l.join(" ")).as_deref(),
        Some("claude --permission-mode manual")
    );
    let a =
        t.d.set_permission_mode("SC-8", PermissionMode::Auto)
            .await
            .unwrap();
    assert_eq!(a.permission_mode, Some(PermissionMode::Auto));
    assert_eq!(
        a.launch.as_deref().map(|l| l.join(" ")).as_deref(),
        Some("claude --permission-mode auto")
    );
    let e =
        t.d.set_permission_mode("SC-8", PermissionMode::All)
            .await
            .unwrap_err();
    assert_eq!(e.code, "mode_unavailable");
}

/// R19, R20: a new job holds an approved snapshot of its profile's actions,
/// lists them in `instructions.md`, and later profile edits do not touch it.
#[tokio::test]
async fn a_new_job_copies_the_profiles_actions() {
    let t = setup().await;
    let p: xherd_core::profile::Profile = serde_json::from_value(serde_json::json!({
        "name": "app",
        "match": [t.repo.path().canonicalize().unwrap().to_string_lossy()],
        "actions": [{"id": "dev", "label": "Dev server", "run": "pnpm dev", "kind": "service"}]
    }))
    .unwrap();
    let p = t.d.create_profile(p).await.unwrap();
    let a = t.d.new_job(req(&t, "SC-41")).await.unwrap();
    assert_eq!(a.actions.len(), 1);
    let act = &a.actions[0];
    assert_eq!(act.def.id, "dev");
    assert_eq!(act.source, xherd_core::action::ActionSource::Profile);
    assert_eq!(
        act.approved.as_deref(),
        Some(xherd_core::action::approval_hash(&act.def).as_str())
    );
    let md = std::fs::read_to_string(
        std::path::Path::new(a.workdir.as_deref().unwrap()).join(".xherd/instructions.md"),
    )
    .unwrap();
    assert!(md.contains("- `dev`: Dev server: `pnpm dev`"), "{md}");

    let mut edited = p.clone();
    edited.actions[0].run = "pnpm start".into();
    t.d.update_profile(&p.id, edited).await.unwrap();
    let again = t.d.store.get_job(&a.id).await.unwrap().unwrap();
    assert_eq!(again.actions[0].def.run, "pnpm dev");
    let b = t.d.new_job(req(&t, "SC-42")).await.unwrap();
    assert_eq!(b.actions[0].def.run, "pnpm start");
}

/// A new job holds the commands xherd found in the repository's files, not
/// approved, after the profile's actions, which keep their ids; they are
/// listed in `instructions.md` for the agent to check.
#[tokio::test]
async fn a_new_job_holds_the_actions_found_in_the_repository() {
    let t = setup().await;
    std::fs::write(
        t.repo.path().join("package.json"),
        r#"{"scripts":{"test":"vitest","dev":"vite"}}"#,
    )
    .unwrap();
    assert!(
        git(t.repo.path(), &["add", "package.json"])
            .status
            .success()
    );
    assert!(
        git(t.repo.path(), &["commit", "-q", "-m", "package"])
            .status
            .success()
    );
    let p: xherd_core::profile::Profile = serde_json::from_value(serde_json::json!({
        "name": "app",
        "match": [t.repo.path().canonicalize().unwrap().to_string_lossy()],
        "actions": [{"id": "dev", "label": "Dev server", "run": "pnpm dev", "kind": "service"}]
    }))
    .unwrap();
    t.d.create_profile(p).await.unwrap();
    let a = t.d.new_job(req(&t, "SC-43")).await.unwrap();
    use xherd_core::action::ActionSource;
    let got: Vec<_> = a
        .actions
        .iter()
        .map(|x| {
            (
                x.def.id.as_str(),
                x.def.run.as_str(),
                x.source,
                x.approved.is_some(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("dev", "pnpm dev", ActionSource::Profile, true),
            ("test", "npm run test", ActionSource::Detected, false),
        ]
    );
    let md = std::fs::read_to_string(
        std::path::Path::new(a.workdir.as_deref().unwrap()).join(".xherd/instructions.md"),
    )
    .unwrap();
    assert!(md.contains("## Detected actions"), "{md}");
    assert!(md.contains("- `test`: Tests: `npm run test`"), "{md}");
}

/// The model (issue #112): request, then the profile's entry for the
/// runtime, then Settings' `runtimeModels`; it goes on the launch line and
/// can be changed (or cleared) later, keeping the permission mode.
#[tokio::test]
async fn the_model_comes_from_the_request_then_the_profile_then_settings() {
    let t = setup().await;
    let line = |a: &Job| a.launch.as_deref().map(|l| l.join(" ")).unwrap();
    let a = t.d.new_job(req(&t, "SC-31")).await.unwrap();
    assert_eq!(a.model, None);
    assert_eq!(line(&a), "claude --permission-mode acceptEdits");

    let saved = t.d.save_config(
        serde_json::from_value(
            serde_json::json!({"runtimeModels": {"claude-code": "haiku", "opencode": ""}}),
        )
        .unwrap(),
    );
    assert!(saved.is_ok(), "{:?}", saved.err().map(|e| e.message));
    let a = t.d.new_job(req(&t, "SC-32")).await.unwrap();
    assert_eq!(a.model.as_deref(), Some("haiku"), "setting");
    assert_eq!(
        line(&a),
        "claude --permission-mode acceptEdits --model haiku"
    );

    let p: xherd_core::profile::Profile = serde_json::from_value(serde_json::json!({
        "name": "app",
        "match": [t.repo.path().canonicalize().unwrap().to_string_lossy()],
        "models": {"claude-code": "sonnet", "opencode": "opencode/x"}
    }))
    .unwrap();
    t.d.create_profile(p).await.unwrap();
    let a = t.d.new_job(req(&t, "SC-33")).await.unwrap();
    assert_eq!(a.model.as_deref(), Some("sonnet"), "profile");

    let mut r = req(&t, "SC-34");
    r.model = Some(" opus ".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.model.as_deref(), Some("opus"), "request");

    let mut r = req(&t, "SC-35");
    r.model = Some("--evil".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "bad_model");

    use xherd_core::permission::PermissionMode;
    t.d.set_permission_mode("SC-34", PermissionMode::Ask)
        .await
        .unwrap();
    let a = t.d.set_model("SC-34", Some("haiku")).await.unwrap();
    assert_eq!(a.model.as_deref(), Some("haiku"));
    assert_eq!(a.requested_model.as_deref(), Some("haiku"));
    // R7: a continued job is asked for that model too, not for one that the
    // profile or a tier gave.
    let profiled = t.d.store.list_jobs().await.unwrap();
    let profiled = profiled.iter().find(|j| j.name == "sc-33").unwrap();
    assert_eq!(profiled.requested_model, None);
    assert_eq!(
        line(&a),
        "claude --permission-mode manual --model haiku",
        "mode kept"
    );
    let a =
        t.d.set_permission_mode("SC-34", PermissionMode::Auto)
            .await
            .unwrap();
    assert_eq!(
        line(&a),
        "claude --permission-mode auto --model haiku",
        "model kept"
    );
    let a = t.d.set_model("SC-34", Some("")).await.unwrap();
    assert_eq!(a.model, None);
    assert_eq!(line(&a), "claude --permission-mode auto");
    assert_eq!(
        t.d.set_model("SC-34", Some("a b")).await.unwrap_err().code,
        "bad_model"
    );

    let bad = t.d.save_config(
        serde_json::from_value(serde_json::json!({"runtimeModels": {"github": "x"}})).unwrap(),
    );
    assert!(bad.unwrap_err().message.contains("runtimeModels"));
}

/// R6, R7: an agent without a model of its own runs its tier's, over
/// Settings' default; editing the agent leaves its jobs alone.
#[tokio::test]
async fn an_agents_tier_picks_the_model_on_the_launch_line() {
    let t = setup().await;
    t.d.save_config(
        serde_json::from_value(serde_json::json!({"runtimeModels": {"claude-code": "other"}}))
            .unwrap(),
    )
    .unwrap();
    let mut jobs = Vec::new();
    for (tier, model) in [("high", "opus"), ("medium", "sonnet"), ("low", "haiku")] {
        let mut def = saved(tier);
        def.tier = serde_json::from_value(tier.into()).unwrap();
        t.d.create_agent(def).await.unwrap();
        let j =
            t.d.new_agent_job(tier, from_agent(&t, "ignored"))
                .await
                .unwrap();
        assert_eq!(j.model.as_deref(), Some(model), "{tier}");
        let line = j.launch.clone().unwrap().join(" ");
        assert!(line.ends_with(&format!("--model {model}")), "{line}");
        jobs.push(j);
    }
    let mut def = saved("high");
    def.tier = Default::default();
    t.d.update_agent("high", def).await.unwrap();
    let j = t.d.action(&jobs[0].name, UserAction::Get).await.unwrap();
    assert_eq!(j.model.as_deref(), Some("opus"));
    assert_eq!(j.launch, jobs[0].launch);

    // R5: a Settings override applies to the next job without a restart; an
    // empty name leaves that tier on the manifest's model.
    let patch = |v: serde_json::Value| {
        serde_json::from_value(serde_json::json!({ "runtimeTierModels": v })).unwrap()
    };
    t.d.save_config(patch(
        serde_json::json!({"claude-code": {"low": " mine ", "high": ""}}),
    ))
    .unwrap();
    for (agent, model) in [("low", "mine"), ("medium", "sonnet")] {
        let j =
            t.d.new_agent_job(agent, from_agent(&t, "ignored"))
                .await
                .unwrap();
        assert_eq!(j.model.as_deref(), Some(model), "{agent}");
    }
    for bad in [
        serde_json::json!({"claude-code": {"low": "-x"}}),
        serde_json::json!({"github": {"low": "x"}}),
    ] {
        let e = t.d.save_config(patch(bad)).unwrap_err();
        assert!(e.message.contains("runtimeTierModels"), "{}", e.message);
    }
}

/// Model suggestions (issue #112): a runtime's fixed list, or what its list
/// command prints; a failing command gives none and says why.
#[tokio::test]
async fn model_suggestions_come_from_the_list_or_the_command() {
    let t = setup_with(|o| {
        let set = |o: &mut Options, name: &str, v: serde_json::Value| {
            let m = o
                .builtin_plugins
                .iter_mut()
                .find(|m| m.name == name)
                .unwrap();
            m.data.get_mut("terminal").unwrap()["models"] = v;
        };
        set(
            o,
            "opencode",
            serde_json::json!({"command": "printf 'a/b\\tA B\\n-x\\nc/d\\n' | grep /"}),
        );
        set(
            o,
            "codex",
            serde_json::json!({"command": "echo nope >&2; exit 3"}),
        );
    })
    .await;
    let fixed = t.d.runtime_models("claude-code").await.unwrap();
    assert!(fixed.choose && fixed.models.iter().any(|m| m.id == "sonnet"));
    let listed = t.d.runtime_models("opencode").await.unwrap();
    let ids: Vec<&str> = listed.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a/b", "c/d"]);
    assert_eq!(listed.models[0].label.as_deref(), Some("A B"));
    assert_eq!(listed.error, None);
    let failed = t.d.runtime_models("codex").await.unwrap();
    assert!(failed.choose && failed.models.is_empty());
    assert!(failed.error.unwrap().contains("nope"));
    assert_eq!(
        t.d.runtime_models("github").await.unwrap_err().code,
        "unknown_runtime"
    );
}

/// A worktree with version files starts through `xherd toolchain exec`, with
/// the plan written for it (R-652); one without starts the runtime directly.
#[tokio::test]
async fn version_files_wrap_the_launch_in_the_toolchain_step() {
    let t = setup().await;
    std::fs::write(t.repo.path().join(".nvmrc"), "20\n").unwrap();
    git(t.repo.path(), &["add", ".nvmrc"]);
    assert!(
        git(t.repo.path(), &["commit", "-q", "-m", "node"])
            .status
            .success()
    );
    t.d.new_job(req(&t, "SC-7")).await.unwrap();
    let wt =
        t.ws.path()
            .join("worktrees")
            .join(repo_name(&t))
            .join("sc-7");
    for _ in 0..200 {
        if let Some(c) = t.fake.calls().iter().find(|c| c.starts_with("start sc-7 ")) {
            assert_eq!(
                c,
                "start sc-7 xherd toolchain exec -- claude --permission-mode acceptEdits"
            );
            let plan: serde_json::Value =
                serde_json::from_slice(&std::fs::read(wt.join(".xherd/toolchain.json")).unwrap())
                    .unwrap();
            assert_eq!(plan["install"], false);
            assert_eq!(plan["steps"][0]["tool"], "node");
            assert_eq!(plan["steps"][0]["version"], "20");
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("agent never started");
}

/// A worktree with no version files has no `toolchain.env`, and a stale one
/// (here a tracked file, so the worktree starts with it) is removed (R5).
#[tokio::test]
async fn no_version_files_means_no_toolchain_env() {
    let t = setup().await;
    std::fs::create_dir_all(t.repo.path().join(".xherd")).unwrap();
    std::fs::write(
        t.repo.path().join(".xherd/toolchain.env"),
        "PATH=/x:$PATH\n",
    )
    .unwrap();
    git(t.repo.path(), &["add", "-f", ".xherd/toolchain.env"]);
    assert!(
        git(t.repo.path(), &["commit", "-q", "-m", "stale"])
            .status
            .success()
    );
    t.d.new_job(req(&t, "SC-10")).await.unwrap();
    let wt =
        t.ws.path()
            .join("worktrees")
            .join(repo_name(&t))
            .join("sc-10");
    for _ in 0..200 {
        if t.fake.calls().iter().any(|c| c.starts_with("start sc-10 ")) {
            assert!(!wt.join(".xherd/toolchain.env").exists());
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("agent never started");
}

/// Each new worktree is marked trusted in the runtime's file, other entries
/// kept, so no agent stops at the trust dialog (design §4.1).
#[tokio::test]
async fn trusts_each_new_worktree_in_the_runtime_file() {
    let t = setup().await;
    let trust = t.home.path().join("claude.json");
    std::fs::write(
        &trust,
        r#"{"userID": "u", "projects": {"/elsewhere": {"x": 1}}}"#,
    )
    .unwrap();
    let a = t.d.new_job(req(&t, "SC-8")).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&trust).unwrap()).unwrap();
    assert_eq!(v["userID"], "u");
    assert_eq!(v["projects"]["/elsewhere"]["x"], 1);
    let wd = a.workdir.unwrap();
    assert_eq!(v["projects"][&wd]["hasTrustDialogAccepted"], true);
    // The worktree as stored and canonicalised (`/var` → `/private/var`), nothing else.
    assert!(v["projects"].as_object().unwrap().len() <= 3);

    // A trust file that is not JSON is never overwritten: creation refuses.
    std::fs::write(&trust, "{oops").unwrap();
    let e = t.d.new_job(req(&t, "SC-9")).await.unwrap_err();
    assert_eq!(e.code, "runtime_trust");
    assert_eq!(std::fs::read_to_string(&trust).unwrap(), "{oops");
    assert!(
        !git(t.repo.path(), &["rev-parse", "--verify", "SC-9"])
            .status
            .success(),
        "nothing left behind"
    );
}

#[tokio::test]
async fn trust_is_written_only_under_the_worktrees_root() {
    let tmp = tempfile::tempdir().unwrap();
    let w = TrustWriter {
        trust: serde_json::from_value(serde_json::json!({
            "file": tmp.path().join("t.json").to_string_lossy(),
            "projects": "projects", "key": "ok"
        }))
        .unwrap(),
        root: tmp.path().join("worktrees"),
    };
    assert!(w.ensure(tmp.path()).await.is_err());
    assert!(w.ensure(&tmp.path().join("worktrees")).await.is_err());
    assert!(w.ensure(&tmp.path().join("worktrees/r/SC-1")).await.is_ok());
    let text = std::fs::read_to_string(tmp.path().join("t.json")).unwrap();
    assert!(text.contains("worktrees/r/SC-1"), "{text}");
}

#[tokio::test]
async fn refuses_without_a_runtime_plugin() {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::at(home.path());
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    o.builtin_plugins.clear();
    let d = Daemon::start(paths, o).await.unwrap();
    // The runtime is chosen after the repository (a profile may name it).
    let repo = home.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let r = NewJob {
        name: "sc-6".into(),
        ticket: None,
        ticket_key: None,
        slug: None,
        repo: repo.to_string_lossy().into_owned(),
        agent: None,
        agents: Default::default(),
        base: None,
        flow: None,
        pack: None,
        prompt: None,
        autonomy: None,
        permission_mode: None,
        runtime: None,
        driver: None,
        model: None,
        provider: None,
        new_project: None,
        by_device: None,
        files: Vec::new(),
        continues: None,
    };
    assert_eq!(d.new_job(r).await.unwrap_err().code, "runtime_unusable");
}

#[tokio::test]
async fn url_uses_and_fetches_xherds_clone() {
    let t = setup().await;
    // xherd's clone of the URL already exists (cloning over the network is
    // covered by xherd-git's tests); its origin is the local test repo.
    let clone = t.ws.path().join("repos/git.example.com/acme/app");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    let src = t.repo.path().to_string_lossy().into_owned();
    assert!(
        git(
            t.ws.path(),
            &["clone", "-q", &src, &clone.to_string_lossy()]
        )
        .status
        .success()
    );
    git(t.repo.path(), &["branch", "dev"]);

    let clone = std::fs::canonicalize(&clone).unwrap();
    let url = "https://git.example.com/acme/app.git";
    let v = t.d.resolve_repo(url).await.unwrap();
    assert_eq!(v["path"], clone.to_string_lossy().as_ref());
    assert_eq!(
        (v["cloned"].as_bool(), v["warning"].is_null()),
        (Some(false), true)
    );
    assert_eq!(v["base"], "origin/main");
    // Fetched: the branch made after the clone is there.
    assert!(
        v["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b == "origin/dev")
    );

    let mut r = req(&t, "SC-7");
    r.repo = "git@git.example.com:acme/app".into();
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.repo.as_deref(), Some(clone.to_string_lossy().as_ref()));
    assert!(t.ws.path().join("worktrees/app/sc-7").is_dir());

    let known = t.d.known_repos().await.unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].path, clone.to_string_lossy());
    assert_eq!(known[0].last_used, Some(a.created_at));

    let e =
        t.d.resolve_repo("https://git.example.com/acme")
            .await
            .unwrap_err();
    assert_eq!(e.code, "bad_repo_url");
    let e = t.d.resolve_repo("relative/app").await.unwrap_err();
    assert_eq!(e.code, "not_a_repo");
}

#[tokio::test]
async fn opencode_agents_get_its_plugin_file_and_mode() {
    let t = setup().await;
    let mut r = req(&t, "SC-20");
    r.runtime = Some("opencode".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.runtime.as_deref(), Some("opencode"));
    assert_eq!(
        a.next_prompt.as_deref(),
        Some("/xherd/feature SC-20 add login")
    );
    // Default mode `edits`, through opencode's environment variable.
    let launch = a.launch.clone().unwrap();
    assert_eq!(launch[0], "env");
    assert!(launch[1].starts_with("OPENCODE_PERMISSION="), "{launch:?}");
    // Through the version shim, which tells opencode 1 from 2.
    assert_eq!(launch[2..4], ["sh", "-c"]);
    assert_eq!(launch[5..], ["opencode"]);
    let wt = Path::new(a.workdir.as_deref().unwrap());
    // One plugin file for each opencode version, both kept out of git.
    for file in [
        ".opencode/plugin/xherd.js",
        ".opencode/plugins/xherd/index.js",
    ] {
        let js = std::fs::read_to_string(wt.join(file)).unwrap();
        assert!(js.starts_with("// Written by xherd"), "{file}");
        assert!(js.contains(r#""session.idle":"stop""#), "{file}");
        assert!(js.contains(r#""xherd task *""#), "{file}");
        let ignored = git(wt, &["check-ignore", file]);
        assert!(ignored.status.success(), "{file} kept out of git");
    }
    assert!(!wt.join(".claude/settings.local.json").exists());
}

#[tokio::test]
async fn the_runtime_comes_from_the_request_then_the_profile_then_settings() {
    let t = setup().await;
    let a = t.d.new_job(req(&t, "SC-21")).await.unwrap();
    assert_eq!(a.runtime.as_deref(), Some("claude-code"), "setting default");

    let saved = t.d.save_config(
        serde_json::from_value(serde_json::json!({"defaultRuntime": "opencode"})).unwrap(),
    );
    assert!(saved.is_ok(), "{:?}", saved.err().map(|e| e.message));
    let a = t.d.new_job(req(&t, "SC-22")).await.unwrap();
    assert_eq!(a.runtime.as_deref(), Some("opencode"), "changed setting");

    let p: xherd_core::profile::Profile = serde_json::from_value(serde_json::json!({
        "name": "app",
        "match": [t.repo.path().canonicalize().unwrap().to_string_lossy()],
        "runtime": "claude-code"
    }))
    .unwrap();
    t.d.create_profile(p).await.unwrap();
    let a = t.d.new_job(req(&t, "SC-23")).await.unwrap();
    assert_eq!(a.runtime.as_deref(), Some("claude-code"), "profile");

    let mut r = req(&t, "SC-24");
    r.runtime = Some("opencode".into());
    assert_eq!(
        t.d.new_job(r).await.unwrap().runtime.as_deref(),
        Some("opencode")
    );

    let mut r = req(&t, "SC-25");
    r.runtime = Some("github".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "runtime_unusable");
    let bad = t.d.save_config(
        serde_json::from_value(serde_json::json!({"defaultRuntime": "nope"})).unwrap(),
    );
    assert!(bad.unwrap_err().message.contains("defaultRuntime"));
}

/// A ticket URL gets its key from the tracker that reads it, and the key
/// prefixes the branch (#114); a URL no tracker reads stays a plain link.
#[tokio::test]
async fn a_ticket_url_names_the_branch() {
    let t = setup().await;
    let mut r = req(&t, "x");
    r.name = "fix-login".into();
    r.ticket = Some("https://github.com/acme/api/issues/12".into());
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.ticket_key(), Some("#12"));
    assert_eq!(a.branch, "12-fix-login");
    assert_eq!(
        a.next_prompt.as_deref(),
        Some("/xherd:feature https://github.com/acme/api/issues/12 add login")
    );
    let v =
        t.d.resolve_ticket_input("https://github.com/acme/api/issues/12", None)
            .await
            .unwrap();
    assert_eq!(
        (&v["key"], &v["tracker"]),
        (
            &serde_json::json!("#12"),
            &serde_json::json!("github-issues")
        )
    );
    // Jira reads only URLs of its own site, which is not set here.
    let v =
        t.d.resolve_ticket_input("https://acme.atlassian.net/browse/PAY-4", None)
            .await
            .unwrap();
    assert_eq!(
        (&v["key"], &v["tracker"]),
        (&serde_json::Value::Null, &serde_json::Value::Null)
    );
    let v = t.d.resolve_ticket_input("pay-4", None).await.unwrap();
    assert_eq!(
        (&v["key"], &v["tracker"]),
        (&serde_json::json!("PAY-4"), &serde_json::json!("jira"))
    );
}

/// A ticket URL names its repository (#148): the resolve answer carries it,
/// a key or a URL no tracker reads gives none, and with no repository at all
/// the agent is refused as `repo_required`.
#[tokio::test]
async fn a_ticket_url_names_the_repository() {
    let t = setup().await;
    let repo = |v: serde_json::Value| v["repo"].clone();
    let code = |r: Result<Job, ActionError>| r.unwrap_err().code;
    let v =
        t.d.resolve_ticket_input("https://github.com/acme/api/issues/12", None)
            .await
            .unwrap();
    assert_eq!(repo(v), serde_json::json!("https://github.com/acme/api"));
    let v =
        t.d.resolve_ticket_input("https://gitlab.com/acme/sub/api/-/issues/3", None)
            .await
            .unwrap();
    assert_eq!(
        repo(v),
        serde_json::json!("https://gitlab.com/acme/sub/api")
    );
    // No tracker reads a Jira URL here, and a key names no repository.
    for ticket in ["https://acme.atlassian.net/browse/PAY-4", "pay-4", ""] {
        let v = t.d.resolve_ticket_input(ticket, None).await.unwrap();
        assert_eq!(repo(v), serde_json::Value::Null, "{ticket}");
    }

    // No repository and nothing to derive one from.
    for ticket in [
        None,
        Some("PAY-4"),
        Some("https://acme.atlassian.net/browse/PAY-4"),
    ] {
        let mut r = req(&t, "x");
        r.repo = String::new();
        r.ticket = ticket.map(Into::into);
        assert_eq!(code(t.d.new_job(r).await), "repo_required", "{ticket:?}");
    }

    // With the tracker switched off the URL names nothing either.
    let patch =
        serde_json::from_value(serde_json::json!({"disabledPlugins": ["github-issues"]})).unwrap();
    t.d.save_config(patch).unwrap();
    let v =
        t.d.resolve_ticket_input("https://github.com/acme/api/issues/12", None)
            .await
            .unwrap();
    assert_eq!(repo(v), serde_json::Value::Null);
    let mut r = req(&t, "x");
    r.repo = String::new();
    r.ticket = Some("https://github.com/acme/api/issues/12".into());
    assert_eq!(code(t.d.new_job(r).await), "repo_required");

    // An explicit repository wins over the one the ticket names.
    let mut r = req(&t, "x");
    r.ticket = Some("https://github.com/acme/api/issues/12".into());
    let a = t.d.new_job(r).await.unwrap();
    // The daemon canonicalizes the path (macOS tmp is /private/var).
    let expected = t.repo.path().canonicalize().unwrap();
    assert_eq!(a.repo.as_deref(), Some(expected.to_str().unwrap()));
}

#[tokio::test]
async fn cancel_can_remove_the_worktree_and_keeps_the_branch() {
    let t = setup().await;
    let a = t.d.new_job(req(&t, "SC-7")).await.unwrap();
    let wt = std::path::PathBuf::from(a.workdir.clone().unwrap());
    assert!(wt.is_dir());
    let a =
        t.d.action(
            "SC-7",
            UserAction::Cancel {
                remove_worktree: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(a.status, Status::Cancelled);
    assert!(a.worktree_removed_at.is_some());
    assert!(!wt.exists());
    // The branch and the record stay.
    let branches = git(t.repo.path(), &["branch", "--list", "SC-7"]);
    assert!(String::from_utf8_lossy(&branches.stdout).contains("SC-7"));
    assert_eq!(a.workdir.as_deref(), Some(wt.to_string_lossy().as_ref()));
    // Every reader of the worktree answers the same code.
    assert_eq!(
        t.d.diff("SC-7", None, None).await.unwrap_err().code,
        "worktree_removed"
    );
    assert_eq!(t.d.docs("SC-7").await.unwrap_err().code, "worktree_removed");
    assert_eq!(
        t.d.open_targets("SC-7", true, None).await.unwrap_err().code,
        "worktree_removed"
    );
    assert_eq!(
        t.d.action("SC-7", UserAction::Resume)
            .await
            .unwrap_err()
            .code,
        "worktree_removed"
    );
    // A second removal changes nothing.
    let again =
        t.d.action(
            "SC-7",
            UserAction::RemoveWorktree {
                skip_teardown: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(again.worktree_removed_at, a.worktree_removed_at);
}

#[tokio::test]
async fn remove_worktree_only_once_the_agent_is_finished() {
    let t = setup().await;
    let a = t.d.new_job(req(&t, "SC-8")).await.unwrap();
    let wt = std::path::PathBuf::from(a.workdir.clone().unwrap());
    let err =
        t.d.action(
            "SC-8",
            UserAction::RemoveWorktree {
                skip_teardown: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_allowed");
    assert!(wt.is_dir());
    t.d.action(
        "SC-8",
        UserAction::Cancel {
            remove_worktree: false,
        },
    )
    .await
    .unwrap();
    assert!(wt.is_dir());
    // Deleted by hand: the removal prunes git's record of it.
    std::fs::remove_dir_all(&wt).unwrap();
    let a =
        t.d.action(
            "SC-8",
            UserAction::RemoveWorktree {
                skip_teardown: false,
            },
        )
        .await
        .unwrap();
    assert!(a.worktree_removed_at.is_some());
    let list = git(t.repo.path(), &["worktree", "list", "--porcelain"]);
    assert!(!String::from_utf8_lossy(&list.stdout).contains(wt.to_string_lossy().as_ref()));
    // The Ticket tab keeps working: it reads the main checkout's origin.
    let status = t.d.ticket_status("SC-8").await.unwrap();
    assert_eq!(status["posted"], false);
}

// ---- jobs from saved agents (#141, T10) ----

use xherd_core::agent_def::AgentDef;
use xherd_core::autonomy::Autonomy;
use xherd_core::permission::PermissionMode;

fn saved(name: &str) -> AgentDef {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "runtime": "claude-code",
        "autonomy": "important",
        "permissionMode": "auto",
        "instructions": "Be terse.",
        "sensitivePaths": ["secrets/**"],
        "maxDiffLines": 300,
    }))
    .unwrap()
}

fn from_agent(t: &T, agent: &str) -> NewJob {
    let mut r = req(t, "A-1");
    r.name = String::new();
    r.ticket = None;
    r.agent = Some(agent.into());
    r
}

#[tokio::test]
async fn a_job_from_an_agent_keeps_a_snapshot_and_its_instructions() {
    let t = setup().await;
    let def = t.d.create_agent(saved("rev")).await.unwrap().def;
    let j =
        t.d.new_agent_job("rev", from_agent(&t, "ignored"))
            .await
            .unwrap();
    // the default name (R21) and the agent's settings
    assert_eq!(j.name, "rev-1");
    assert_eq!(
        (j.autonomy, j.permission_mode),
        (Autonomy::Important, Some(PermissionMode::Auto))
    );
    let snap = j.agent().cloned().unwrap();
    assert_eq!(
        (snap.id.as_str(), snap.name.as_str(), snap.version),
        (def.id.as_str(), "rev", 1)
    );
    assert!(j.lowered.is_empty());
    let md = std::fs::read_to_string(
        Path::new(j.workdir.as_deref().unwrap()).join(".xherd/instructions.md"),
    )
    .unwrap();
    assert!(md.contains("## Agent instructions") && md.contains("Be terse."));
    // the next default name, and one from a ticket
    let mut r = from_agent(&t, "rev");
    r.ticket = Some("pay-7".into());
    assert_eq!(t.d.new_agent_job("rev", r).await.unwrap().name, "rev-pay-7");
    let k =
        t.d.new_agent_job("rev", from_agent(&t, "rev"))
            .await
            .unwrap();
    assert_eq!(k.name, "rev-2");
    // editing the agent leaves the job as it was
    let mut v2 = saved("rev");
    v2.instructions = Some("Be verbose.".into());
    v2.autonomy = Some(Autonomy::Ask);
    t.d.update_agent("rev", v2).await.unwrap();
    let again = t.d.action(&j.name, UserAction::Get).await.unwrap();
    assert_eq!(again.agent().unwrap().version, 1);
    assert_eq!(again.autonomy, Autonomy::Important);
    // the agent now sees its jobs
    let v = t.d.agent("rev").await.unwrap();
    assert_eq!(v.def.version, 2);
    assert!(t.d.agent_jobs("rev").await.unwrap().len() >= 3);
}

#[tokio::test]
async fn an_agent_job_is_refused_when_the_agent_cannot_start_it() {
    let t = setup().await;
    let code = |r: Result<Job, ActionError>| r.unwrap_err().code;
    assert_eq!(
        code(t.d.new_job(from_agent(&t, "nope")).await),
        "unknown_agent"
    );
    t.d.create_agent(saved("rev")).await.unwrap();
    t.d.archive_agent("rev", true).await.unwrap();
    assert_eq!(
        code(t.d.new_job(from_agent(&t, "rev")).await),
        "agent_archived"
    );
    t.d.archive_agent("rev", false).await.unwrap();
    let mut r = from_agent(&t, "rev");
    r.repo = String::new();
    r.name = "no-repo".into();
    assert_eq!(code(t.d.new_job(r.clone()).await), "repo_required");
    // an agent has no repository of its own: the request names one
    r.repo = t.repo.path().to_string_lossy().into_owned();
    r.name = "from-rev".into();
    assert_eq!(t.d.new_job(r).await.unwrap().agent().unwrap().name, "rev");
}

#[tokio::test]
async fn the_profile_is_a_ceiling_for_autonomy_and_mode() {
    let t = setup().await;
    let real = std::fs::canonicalize(t.repo.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut p = xherd_core::profile::Profile {
        name: "Local".into(),
        matches: vec![real],
        ..Default::default()
    };
    p.autonomy = Some(Autonomy::Ask);
    p.permission_mode = Some(PermissionMode::Edits);
    t.d.create_profile(p).await.unwrap();
    t.d.create_agent(saved("rev")).await.unwrap();
    let j =
        t.d.new_agent_job("rev", from_agent(&t, "rev"))
            .await
            .unwrap();
    assert_eq!(
        (j.autonomy, j.permission_mode),
        (Autonomy::Ask, Some(PermissionMode::Edits))
    );
    assert_eq!(j.lowered.len(), 2);
    assert_eq!(
        (j.lowered[0].field.as_str(), j.lowered[0].to.as_str()),
        ("autonomy", "ask")
    );
    // live changes cannot go above it either
    let e =
        t.d.set_permission_mode(&j.name, PermissionMode::Auto)
            .await
            .unwrap_err();
    assert_eq!(e.code, "above_profile");
    let e =
        t.d.action(
            &j.name,
            UserAction::SetAutonomy {
                level: Autonomy::Important,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "above_profile");
    // at or below it is fine, and clears that note
    let j =
        t.d.set_permission_mode(&j.name, PermissionMode::Ask)
            .await
            .unwrap();
    assert_eq!(j.permission_mode, Some(PermissionMode::Ask));
    assert_eq!(j.lowered.len(), 1);
}

#[tokio::test]
async fn a_busy_agent_counts_its_live_jobs_and_cannot_be_deleted() {
    let t = setup().await;
    t.d.create_agent(saved("rev")).await.unwrap();
    let j =
        t.d.new_agent_job("rev", from_agent(&t, "rev"))
            .await
            .unwrap();
    for _ in 0..200 {
        if t.d.action(&j.name, UserAction::Get).await.unwrap().status == Status::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let v = t.d.agent("rev").await.unwrap();
    assert_eq!(
        (v.live_jobs, v.last_job.as_deref()),
        (1, Some(j.name.as_str()))
    );
    assert_eq!(
        t.d.delete_agent("rev").await.unwrap_err().code,
        "agent_busy"
    );
}

// ---- skills copied into the worktree (#141, T16) ----

use xherd_daemon::skills::{NewSkill, NewSkillFile};

/// A skill with a nested file, in the library.
async fn add_skill(t: &T, name: &str) -> String {
    let main = format!("---\nname: {name}\ndescription: Does {name}\n---\nSteps.\n");
    t.d.create_skill(NewSkill {
        name: name.into(),
        text: None,
        files: Some(vec![
            NewSkillFile {
                path: "SKILL.md".into(),
                text: Some(main),
                base64: None,
            },
            NewSkillFile {
                path: "ref/notes.md".into(),
                text: Some("notes".into()),
                base64: None,
            },
        ]),
        replace: false,
    })
    .await
    .unwrap()
    .info
    .sha256
}

fn skilled(name: &str, runtime: &str, skills: &[&str]) -> AgentDef {
    let mut v = serde_json::to_value(saved(name)).unwrap();
    v["runtime"] = runtime.into();
    v["skills"] = serde_json::json!(skills);
    serde_json::from_value(v).unwrap()
}

fn worktree(j: &Job) -> &Path {
    Path::new(j.workdir.as_deref().unwrap())
}

#[tokio::test]
async fn an_agents_skills_are_copied_and_kept_out_of_git() {
    let t = setup().await;
    let sha = add_skill(&t, "lint-fix").await;
    add_skill(&t, "other").await;
    t.d.create_agent(skilled("rev", "claude-code", &["lint-fix", "other"]))
        .await
        .unwrap();
    let exclude = t.repo.path().join(".git/info/exclude");
    let before = std::fs::read_to_string(&exclude).unwrap_or_default();

    let j =
        t.d.new_agent_job("rev", from_agent(&t, "rev"))
            .await
            .unwrap();
    let wt = worktree(&j);
    let dir = wt.join(".claude/skills/lint-fix");
    assert!(
        std::fs::read_to_string(dir.join("SKILL.md"))
            .unwrap()
            .contains("Does lint-fix")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("ref/notes.md")).unwrap(),
        "notes"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "*\n"
    );

    // recorded on the job, hash included
    let skills = j.agent().unwrap().skills.clone();
    assert_eq!(skills.len(), 2);
    assert!(skills.iter().all(|s| s.installed && s.skipped.is_none()));
    assert_eq!(
        (skills[0].name.as_str(), skills[0].sha256.as_str()),
        ("lint-fix", sha.as_str())
    );
    // and stored: the next read of the job has it
    let again = t.d.action(&j.name, UserAction::Get).await.unwrap();
    assert_eq!(again.agent().unwrap().skills, skills);

    // git sees nothing, in the worktree or in the main checkout
    for dir in [wt, t.repo.path()] {
        let st = git(dir, &["status", "--porcelain", "--untracked-files=all"]);
        let out = String::from_utf8_lossy(&st.stdout).into_owned();
        assert!(!out.contains("skills"), "{dir:?}: {out}");
    }
    assert!(!t.repo.path().join(".claude").exists());
    // xherd adds its own lines to the shared exclude at creation; none is for skills
    let after = std::fs::read_to_string(&exclude).unwrap_or_default();
    assert!(!after.contains("skills"), "{after}");
    assert_eq!(after.lines().count(), before.lines().count() + 2, "{after}");

    // the prompt never carries them
    let prompt = j.next_prompt.unwrap_or_default();
    assert!(!prompt.contains("Steps."), "{prompt}");
}

#[tokio::test]
async fn a_skill_the_repository_already_has_is_left_alone() {
    let t = setup().await;
    add_skill(&t, "lint-fix").await;
    add_skill(&t, "other").await;
    let own = t.repo.path().join(".claude/skills/lint-fix");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("SKILL.md"), "the repo's own").unwrap();
    assert!(git(t.repo.path(), &["add", "-A"]).status.success());
    assert!(
        git(t.repo.path(), &["commit", "-q", "-m", "skill"])
            .status
            .success()
    );
    t.d.create_agent(skilled("rev", "claude-code", &["lint-fix", "other"]))
        .await
        .unwrap();

    let j =
        t.d.new_agent_job("rev", from_agent(&t, "rev"))
            .await
            .unwrap();
    let wt = worktree(&j);
    assert_eq!(
        std::fs::read_to_string(wt.join(".claude/skills/lint-fix/SKILL.md")).unwrap(),
        "the repo's own"
    );
    assert!(!wt.join(".claude/skills/lint-fix/.gitignore").exists());
    assert!(wt.join(".claude/skills/other/SKILL.md").is_file());
    let skills = j.agent().cloned().unwrap().skills;
    assert_eq!(
        (skills[0].installed, skills[0].skipped.as_deref()),
        (false, Some("the repository has its own"))
    );
    assert!(skills[1].installed);
    let st = git(wt, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(
        st.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&st.stdout)
    );
}

#[tokio::test]
async fn a_runtime_without_a_skill_folder_skips_them_and_still_creates_the_job() {
    // opencode with its target (built in), then without it
    let t = setup().await;
    add_skill(&t, "lint-fix").await;
    t.d.create_agent(skilled("oc", "opencode", &["lint-fix"]))
        .await
        .unwrap();
    let j = t.d.new_agent_job("oc", from_agent(&t, "oc")).await.unwrap();
    assert!(
        worktree(&j)
            .join(".opencode/skills/lint-fix/SKILL.md")
            .is_file()
    );
    assert!(j.agent().unwrap().skills[0].installed);

    let t = setup_with(|o| {
        let rt = o
            .builtin_plugins
            .iter_mut()
            .find(|m| m.name == "opencode")
            .unwrap();
        rt.data
            .get_mut("terminal")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("skills");
    })
    .await;
    let sha = add_skill(&t, "lint-fix").await;
    t.d.create_agent(skilled("oc", "opencode", &["lint-fix"]))
        .await
        .unwrap();
    let j = t.d.new_agent_job("oc", from_agent(&t, "oc")).await.unwrap();
    let wt = worktree(&j);
    assert!(!wt.join(".opencode/skills").exists());
    let s = j.agent().unwrap().skills.clone();
    assert_eq!(s.len(), 1);
    assert_eq!(
        (
            s[0].installed,
            s[0].skipped.as_deref(),
            s[0].sha256.as_str()
        ),
        (false, Some("opencode has no skill folder"), sha.as_str())
    );
}

#[tokio::test]
async fn agent_memory_is_copied_into_the_job_when_it_is_created() {
    let t = setup().await;
    t.d.create_agent(saved("mem")).await.unwrap();
    // nothing remembered yet: no section
    assert_eq!(t.d.agent_memory("mem").await.unwrap()["version"], 0);
    let first =
        t.d.new_agent_job("mem", from_agent(&t, "mem"))
            .await
            .unwrap();
    assert!(first.agent().unwrap().memory.is_none());
    let md = |j: &xherd_core::Job| {
        std::fs::read_to_string(
            Path::new(j.workdir.as_deref().unwrap()).join(".xherd/instructions.md"),
        )
        .unwrap()
    };
    assert!(!md(&first).contains("## Agent memory"));
    // saved memory reaches the next job, after the instructions
    t.d.set_agent_memory("mem", "Tests live in qa/.")
        .await
        .unwrap();
    let second =
        t.d.new_agent_job("mem", from_agent(&t, "mem"))
            .await
            .unwrap();
    let text = md(&second);
    assert!(text.contains("## Agent memory") && text.contains("Tests live in qa/."));
    assert!(text.find("## Agent instructions") < text.find("## Agent memory"));
    // a later edit leaves the job's copy alone
    let v = t.d.set_agent_memory("mem", "Changed.").await.unwrap();
    assert_eq!(v["version"], 2);
    let again = t.d.action(&second.name, UserAction::Get).await.unwrap();
    assert_eq!(
        again.agent().unwrap().memory.as_deref(),
        Some("Tests live in qa/.")
    );
    // too long, and unknown agents
    let long = "x".repeat(4001);
    assert_eq!(
        t.d.set_agent_memory("mem", &long).await.unwrap_err().code,
        "bad_memory"
    );
    assert!(t.d.set_agent_memory("nobody", "x").await.is_err());
}

/// R30: the third job without an agent with the same setup in the same repo
/// gets a suggestion and one notice; the first two and a fourth do not, and
/// neither does a different setup or `suggestAgents` off.
#[tokio::test]
async fn the_third_job_with_the_same_setup_gets_a_suggestion() {
    let t = setup().await;
    let mut rx = t.d.hub.subscribe();
    let mut made = Vec::new();
    for n in ["one", "two", "three", "four"] {
        let mut r = req(&t, "");
        r.name = n.into();
        made.push(t.d.new_job(r).await.unwrap());
    }
    let reasons: Vec<_> = made
        .iter()
        .map(|j| j.suggestion.as_ref().map(|s| s.reason.as_str()))
        .collect();
    assert_eq!(reasons, [None, None, Some("repeated"), None]);
    let mut notices = 0;
    while let Ok(c) = rx.try_recv() {
        if let Change::Notify { kind, .. } = c
            && kind == "suggestion"
        {
            notices += 1;
        }
    }
    assert_eq!(notices, 1);
}

#[tokio::test]
async fn a_different_setup_does_not_count_for_the_third_job_rule() {
    let t = setup().await;
    for (n, autonomy) in [("one", "ask"), ("two", "ask"), ("three", "important")] {
        let mut r = req(&t, "");
        r.name = n.into();
        r.autonomy = serde_json::from_value(serde_json::json!(autonomy)).unwrap();
        let j = t.d.new_job(r).await.unwrap();
        assert!(j.suggestion.is_none(), "{n}");
    }
}

// ---- several agents in one job (#141, D26, T23) ----

fn assign(stage: &str, agent: &str, human: bool) -> xherd_core::resolve::Assignment {
    xherd_core::resolve::Assignment {
        stage: stage.into(),
        agent_id: agent.into(),
        human,
    }
}

#[tokio::test]
async fn a_job_bakes_every_agent_of_its_workflow_and_starts_on_the_first_stages() {
    let t = setup().await;
    let dev = t.d.create_agent(saved("dev")).await.unwrap().def;
    let arch = t.d.create_agent(saved("architect")).await.unwrap().def;
    let rev = t.d.create_agent(saved("reviewer")).await.unwrap().def;
    t.d.set_assignments(
        "xherd",
        "feature",
        vec![
            assign("design", "architect", false),
            assign("review", "reviewer", true),
        ],
    )
    .await
    .unwrap();
    // `--agent dev` fills the unassigned stages (before the previous one);
    // the request gives `ship` its own agent.
    let mut r = from_agent(&t, "dev");
    r.name = "multi".into();
    r.agents.insert("ship".into(), "architect".into());
    let j = t.d.new_job(r).await.unwrap();
    let at = |s: &str| j.stage_agents[s].agent.as_str();
    assert_eq!(at("spec"), dev.id);
    assert_eq!(at("design"), arch.id);
    assert_eq!(at("tasks"), dev.id);
    assert_eq!(at("implement"), dev.id);
    assert_eq!(at("review"), rev.id);
    assert_eq!(at("ship"), arch.id);
    assert!(j.stage_agents["review"].human && !j.stage_agents["design"].human);
    assert_eq!(j.default_agent.as_deref(), Some(dev.id.as_str()));
    assert_eq!(j.current_agent.as_deref(), Some(dev.id.as_str()));
    assert_eq!(j.agents.len(), 3);
    // each agent carries what it resolved to
    let g = &j.agents[&rev.id];
    assert_eq!(g.runtime, "claude-code");
    assert_eq!(g.autonomy, Some(Autonomy::Important));
    assert_eq!(g.permission_mode, Some(PermissionMode::Auto));
    assert!(!g.launch.is_empty() && !g.fell_back);
    // the job starts as its first stage's agent
    assert_eq!(j.autonomy, Autonomy::Important);
    assert_eq!(j.launch.as_deref(), Some(&j.agent().unwrap().launch[..]));
    // every agent sees the job
    for a in ["dev", "architect", "reviewer"] {
        assert_eq!(t.d.agent_jobs(a).await.unwrap().len(), 1, "{a}");
    }
}

#[tokio::test]
async fn without_a_default_an_unassigned_stage_follows_the_one_before() {
    let t = setup().await;
    let arch = t.d.create_agent(saved("architect")).await.unwrap().def;
    t.d.set_assignments(
        "xherd",
        "feature",
        vec![assign("design", "architect", false)],
    )
    .await
    .unwrap();
    let mut r = req(&t, "A-2");
    r.name = "later".into();
    r.ticket = None;
    let j = t.d.new_job(r).await.unwrap();
    // `spec` has no agent: the session starts plain, the agent comes at design
    assert!(!j.stage_agents.contains_key("spec"));
    assert_eq!(j.stage_agents["design"].agent, arch.id);
    assert_eq!(j.stage_agents["tasks"].agent, arch.id);
    assert_eq!(j.stage_agents["review"].agent, arch.id);
    assert_eq!(j.current_agent, None);
    assert_eq!(j.default_agent, None);
    assert!(j.agent().is_none() && j.agents.len() == 1);
    assert_eq!(j.autonomy, Autonomy::Ask);
}

#[tokio::test]
async fn a_job_copies_the_fresh_check_stages_and_keeps_them() {
    let t = setup().await;
    // off: no field, no section
    let mut r = req(&t, "F-1");
    r.name = "plain".into();
    r.ticket = None;
    let off = t.d.new_job(r).await.unwrap();
    assert!(off.fresh_checks.is_empty());
    let md = std::fs::read_to_string(worktree(&off).join(".xherd/instructions.md")).unwrap();
    assert!(!md.contains("## Fresh-context check"));

    // on for spec and design
    t.d.set_flow_settings(
        "xherd",
        "feature",
        vec![],
        Some(vec!["spec".into(), "design".into()]),
    )
    .await
    .unwrap();
    let mut r = req(&t, "F-2");
    r.name = "checked".into();
    r.ticket = None;
    let on = t.d.new_job(r).await.unwrap();
    assert_eq!(
        on.fresh_checks
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["design", "spec"]
    );
    let md = std::fs::read_to_string(worktree(&on).join(".xherd/instructions.md")).unwrap();
    assert!(md.contains("## Fresh-context check") && md.contains("- `spec`\n"));

    // a later change leaves the job as it was
    t.d.set_flow_settings("xherd", "feature", vec![], Some(vec![]))
        .await
        .unwrap();
    let md = std::fs::read_to_string(worktree(&on).join(".xherd/instructions.md")).unwrap();
    assert!(md.contains("- `design`\n") && md.contains("- `spec`\n"));
    let mut r = req(&t, "F-3");
    r.name = "after".into();
    r.ticket = None;
    assert!(t.d.new_job(r).await.unwrap().fresh_checks.is_empty());
}

#[tokio::test]
async fn an_agent_on_its_fallback_runtime_is_recorded_once() {
    let t = setup().await;
    let mut d = saved("flaky");
    d.runtime = "opencode".into();
    d.fallback_runtime = Some("claude-code".into());
    d.tier = serde_json::from_value("low".into()).unwrap();
    t.d.create_agent(d).await.unwrap();
    // the preferred runtime works: no fallback
    let mut r = from_agent(&t, "flaky");
    r.name = "first".into();
    let a = t.d.new_job(r).await.unwrap();
    assert_eq!(a.runtime.as_deref(), Some("opencode"));
    assert!(!a.agent().unwrap().fell_back);
    // switched off: the fallback runs it
    let off = t.d.save_config(
        serde_json::from_value(serde_json::json!({"disabledPlugins": ["opencode"]})).unwrap(),
    );
    assert!(off.is_ok(), "{:?}", off.err().map(|e| e.message));
    let mut r = from_agent(&t, "flaky");
    r.name = "second".into();
    let b = t.d.new_job(r).await.unwrap();
    assert_eq!(b.runtime.as_deref(), Some("claude-code"));
    let g = b.agent().unwrap();
    assert!(g.fell_back && g.runtime == "claude-code");
    // R7: the tier is that of the runtime the job uses
    assert_eq!(b.model.as_deref(), Some("haiku"));
    let ev = t.d.store.events(&b.id, 20).await.unwrap();
    assert_eq!(ev.iter().filter(|e| e.kind == "agent-fallback").count(), 1);
    assert!(
        t.d.store
            .events(&a.id, 20)
            .await
            .unwrap()
            .iter()
            .all(|e| e.kind != "agent-fallback")
    );
}

#[tokio::test]
async fn agents_on_different_runtimes_and_unknown_stages_are_refused() {
    let t = setup().await;
    t.d.create_agent(saved("dev")).await.unwrap();
    let mut oc = saved("oc");
    oc.runtime = "opencode".into();
    t.d.create_agent(oc).await.unwrap();
    let mut r = from_agent(&t, "dev");
    r.name = "mixed".into();
    r.agents.insert("review".into(), "oc".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "mixed_runtime");
    let mut r = from_agent(&t, "dev");
    r.name = "nostage".into();
    r.agents.insert("deploy".into(), "dev".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "unknown_stage");
    let mut r = from_agent(&t, "dev");
    r.name = "ghost".into();
    r.agents.insert("review".into(), "nobody".into());
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "unknown_agent");
    // nothing was left behind by the refused ones
    assert!(t.d.store.list_jobs().await.unwrap().is_empty());
}

fn attached(name: &str, bytes: &[u8]) -> xherd_core::new::NewFile {
    xherd_core::new::NewFile {
        name: name.into(),
        bytes: bytes.to_vec(),
    }
}

/// Nothing a refused request may leave: worktree, branch (R3).
fn nothing_left(t: &T, name: &str, branch: &str) {
    assert!(
        !t.ws
            .path()
            .join("worktrees")
            .join(repo_name(t))
            .join(name)
            .exists()
    );
    assert!(
        !git(
            t.repo.path(),
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}")
            ]
        )
        .status
        .success()
    );
}

/// R2: attached files are stored in the new worktree and their paths end the
/// first prompt, after the flow's own start command.
#[tokio::test]
async fn attached_files_are_stored_and_listed_at_the_end_of_the_prompt() {
    let t = setup().await;
    let mut r = req(&t, "SC-20");
    r.files = vec![attached("shot.png", b"one"), attached("notes.txt", b"two")];
    let a = t.d.new_job(r).await.unwrap();
    let up = worktree(&a).join(".xherd/uploads");
    assert_eq!(std::fs::read(up.join("shot.png")).unwrap(), b"one");
    assert_eq!(std::fs::read(up.join("notes.txt")).unwrap(), b"two");
    let p = a.next_prompt.clone().unwrap();
    assert!(p.starts_with("/xherd:feature SC-20 add login\n\n"), "{p}");
    let (shot, notes) = (up.join("shot.png"), up.join("notes.txt"));
    assert!(
        p.ends_with(&format!("- {}\n- {}", shot.display(), notes.display())),
        "{p}"
    );
    // The folder is private, never part of the branch.
    let status = git(
        worktree(&a),
        &["status", "--porcelain", "--untracked-files=all"],
    );
    assert!(status.stdout.is_empty());
}

/// R2, R5: files with no text still start the job (the flow's command comes
/// first, then the paths).
#[tokio::test]
async fn files_without_text_still_list_their_paths() {
    let t = setup().await;
    let mut r = req(&t, "SC-21");
    r.prompt = None;
    r.files = vec![attached("a.txt", b"x")];
    let a = t.d.new_job(r).await.unwrap();
    let p = a.next_prompt.unwrap();
    assert!(p.starts_with("/xherd:feature SC-21"), "{p}");
    assert!(p.contains("Files the user attached"), "{p}");
    assert!(p.ends_with("a.txt"), "{p}");

    // `flow: none` has no command: the paths alone are the prompt's tail,
    // but text is still required (R5).
    let mut r = req(&t, "SC-22");
    r.flow = Some("none".into());
    r.prompt = None;
    r.files = vec![attached("a.txt", b"x")];
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "prompt_required");
    nothing_left(&t, "sc-22", "SC-22");
}

/// R3, R4: a file over the live limits is refused before anything exists.
#[tokio::test]
async fn files_over_the_limits_are_refused_before_anything_is_made() {
    let t = setup().await;
    t.d.save_config(ConfigPatch {
        upload_max_bytes: Some(4),
        upload_max_job_bytes: Some(100),
        upload_max_files: Some(2),
        ..Default::default()
    })
    .unwrap();
    let mut r = req(&t, "SC-23");
    r.files = vec![attached("big.bin", b"12345")];
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "too_large");
    nothing_left(&t, "sc-23", "SC-23");

    let mut r = req(&t, "SC-24");
    r.files = vec![
        attached("a", b"1"),
        attached("b", b"1"),
        attached("c", b"1"),
    ];
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "too_large");
    nothing_left(&t, "sc-24", "SC-24");
    assert!(t.d.store.list_jobs().await.unwrap().is_empty());
}

/// R7: a paired device that asks for mode `all` is refused before any file is
/// stored.
#[tokio::test]
async fn a_device_with_mode_all_is_refused_before_storing_files() {
    use xherd_core::permission::PermissionMode;
    let t = setup().await;
    let mut r = req(&t, "SC-25");
    r.by_device = Some("phone".into());
    r.permission_mode = Some(PermissionMode::All);
    r.files = vec![attached("a.txt", b"x")];
    assert_eq!(t.d.new_job(r).await.unwrap_err().code, "device_limit");
    nothing_left(&t, "sc-25", "SC-25");
}

fn continuing(t: &T, old: &Job, memory: Option<&str>) -> NewJob {
    let mut r = req(t, "SC-9");
    r.ticket = None;
    r.name = "login-2".into();
    r.base = Some(old.branch.clone());
    r.flow = Some("auto".into());
    r.continues = Some(xherd_core::new::Continues {
        job_id: old.id.clone(),
        name: old.name.clone(),
        memory: memory.map(String::from),
    });
    r
}

/// A job that continues another (#266): the memory is copied, the first
/// command names the old job and the pull request target, and the link is
/// kept.
#[tokio::test]
async fn continue_copies_memory_and_links_the_old_job() {
    let t = setup().await;
    let mut r = req(&t, "SC-1");
    r.name = "login".into();
    let old = t.d.new_job(r).await.unwrap();
    let b =
        t.d.new_job(continuing(&t, &old, Some("## State\nold notes\n")))
            .await
            .unwrap();
    assert_eq!(b.continued_from.as_deref(), Some(old.id.as_str()));
    assert_eq!(b.base.as_deref(), Some(old.branch.as_str()));
    assert_eq!(b.pr_base.as_deref(), Some("main"));
    let wt = PathBuf::from(b.workdir.as_deref().unwrap());
    assert_eq!(
        std::fs::read_to_string(wt.join(".xherd/spec/memory.md")).unwrap(),
        "## State\nold notes\n"
    );
    let first = b.next_prompt.as_deref().unwrap();
    assert!(first.contains("login"), "{first}");
    assert!(first.contains("memory.md"), "{first}");
    assert!(first.contains("main"), "{first}");
    assert!(first.ends_with("add login"), "{first}");
    let ev = t.d.store.events(&b.id, 20).await.unwrap();
    let e = ev.iter().find(|e| e.kind == "created-from").unwrap();
    assert_eq!(e.payload.as_ref().unwrap()["job"], old.id);
}

/// Continuing a continuation keeps the first pull request target.
#[tokio::test]
async fn continue_of_a_continuation_keeps_the_pr_target() {
    let t = setup().await;
    let mut r = req(&t, "SC-1");
    r.name = "login".into();
    let mut old = t.d.new_job(r).await.unwrap();
    // Let the old job's actor finish saving its own state first.
    for _ in 0..200 {
        let ev = t.d.store.events(&old.id, 20).await.unwrap();
        if ev.iter().any(|e| e.kind == "session-started") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    old = t.d.store.get_job(&old.id).await.unwrap().unwrap();
    old.pr_base = Some("develop".into());
    t.d.store.put_job(&old).await.unwrap();
    let b = t.d.new_job(continuing(&t, &old, None)).await.unwrap();
    assert_eq!(b.pr_base.as_deref(), Some("develop"));
}

/// No memory to copy: no file is written.
#[tokio::test]
async fn continue_without_memory_writes_none() {
    let t = setup().await;
    let mut r = req(&t, "SC-1");
    r.name = "login".into();
    let old = t.d.new_job(r).await.unwrap();
    let b = t.d.new_job(continuing(&t, &old, None)).await.unwrap();
    let wt = PathBuf::from(b.workdir.as_deref().unwrap());
    assert!(!wt.join(".xherd/spec/memory.md").exists());
    assert_eq!(b.continued_from.as_deref(), Some(old.id.as_str()));
}

// ---- Daemon::continue_job (#266) ----

/// A job with a commit and a memory.md in its worktree, then cancelled.
async fn cancelled_job(t: &T, remove_worktree: bool) -> Job {
    let mut r = req(t, "SC-1");
    r.name = "login".into();
    let old = t.d.new_job(r).await.unwrap();
    let wt = PathBuf::from(old.workdir.as_deref().unwrap());
    std::fs::write(wt.join("login.rs"), "login\n").unwrap();
    assert!(git(&wt, &["add", "login.rs"]).status.success());
    assert!(git(&wt, &["commit", "-q", "-m", "login"]).status.success());
    std::fs::write(wt.join(".xherd/spec/memory.md"), "## State\nold notes\n").unwrap();
    t.d.action("login", UserAction::Cancel { remove_worktree })
        .await
        .unwrap()
}

/// A cancelled job continues: the new branch starts at the old tip, the memory
/// is copied, both events are logged and the old job is as it was.
#[tokio::test]
async fn continue_of_a_cancelled_job_starts_at_the_old_tip() {
    let t = setup().await;
    let old = cancelled_job(&t, false).await;
    let (b, warning) =
        t.d.continue_job(
            "login",
            ContinueReq {
                prompt: Some("also add logout".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(warning, None);
    assert_eq!(b.name, "login-2");
    assert_eq!(b.continued_from.as_deref(), Some(old.id.as_str()));
    assert_eq!(b.base.as_deref(), Some(old.branch.as_str()));
    assert_eq!(b.flow.as_deref(), Some("auto"));
    assert_eq!(b.ticket, old.ticket);
    let wt = PathBuf::from(b.workdir.as_deref().unwrap());
    assert_eq!(rev(&wt, "HEAD"), rev(t.repo.path(), &old.branch));
    assert_eq!(
        std::fs::read_to_string(wt.join(".xherd/spec/memory.md")).unwrap(),
        "## State\nold notes\n"
    );
    assert!(
        b.next_prompt
            .as_deref()
            .unwrap()
            .ends_with("also add logout")
    );
    let after = t.d.action("login", UserAction::Get).await.unwrap();
    assert_eq!(after.status, Status::Cancelled);
    let ev = t.d.store.events(&old.id, 50).await.unwrap();
    let e = ev.iter().find(|e| e.kind == "user.continue").unwrap();
    assert_eq!(e.payload.as_ref().unwrap()["job"], b.id);
    let ev = t.d.store.events(&b.id, 50).await.unwrap();
    assert!(ev.iter().any(|e| e.kind == "created-from"));
    // A second continuation takes the next free name.
    let (c, _) =
        t.d.continue_job("login", ContinueReq::default())
            .await
            .unwrap();
    assert_eq!(c.name, "login-3");
}

/// A done job continues too.
#[tokio::test]
async fn continue_of_a_done_job_works() {
    let t = setup().await;
    let mut r = req(&t, "SC-1");
    r.name = "login".into();
    let first = t.d.new_job(r).await.unwrap();
    let mut done = first.clone();
    done.id = xherd_core::new_id();
    done.name = "login-done".into();
    done.status = Status::Done;
    t.d.create_job(done).await.unwrap();
    let (b, _) =
        t.d.continue_job("login-done", ContinueReq::default())
            .await
            .unwrap();
    assert_eq!(b.name, "login-done-2");
    assert_eq!(b.base.as_deref(), Some(first.branch.as_str()));
    let old = t.d.action("login-done", UserAction::Get).await.unwrap();
    assert_eq!(old.status, Status::Done);
}

/// A job that is neither done nor cancelled is refused.
#[tokio::test]
async fn continue_of_a_running_job_is_not_allowed() {
    let t = setup().await;
    let mut r = req(&t, "SC-1");
    r.name = "login".into();
    t.d.new_job(r).await.unwrap();
    let e =
        t.d.continue_job("login", ContinueReq::default())
            .await
            .unwrap_err();
    assert_eq!(e.code, "not_allowed");
}

/// The branch is gone: refused, unless the user starts from the default base.
/// A removed worktree starts with a warning and no memory.
#[tokio::test]
async fn continue_with_a_deleted_branch_needs_the_default_base() {
    let t = setup().await;
    let old = cancelled_job(&t, true).await;
    assert!(
        git(t.repo.path(), &["branch", "-D", &old.branch])
            .status
            .success()
    );
    let e =
        t.d.continue_job("login", ContinueReq::default())
            .await
            .unwrap_err();
    assert_eq!(e.code, "branch_missing");
    let (b, warning) =
        t.d.continue_job(
            "login",
            ContinueReq {
                from_default_base: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(b.base.as_deref(), Some("main"));
    assert!(warning.unwrap().contains("memory.md"));
    let wt = PathBuf::from(b.workdir.as_deref().unwrap());
    assert!(!wt.join(".xherd/spec/memory.md").exists());
}

/// A fake file manager: writes the arguments it got to `<dir>/got`, prints
/// `boom` on stderr and exits with `code`.
fn fake_opener(dir: &Path, code: i32) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("opener.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf %s \"$*\" > '{}'\necho boom >&2\nexit {code}\n",
            dir.join("got").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    vec![script.to_string_lossy().into_owned()]
}

#[tokio::test]
async fn open_in_files_runs_the_opener_with_the_worktree() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let t = setup_with(|o| o.file_opener = Some(opener)).await;
    let a = t.d.new_job(req(&t, "SC-7")).await.unwrap();
    t.d.open_files("SC-7", None).await.unwrap();
    let got = std::fs::read_to_string(bin.path().join("got")).unwrap();
    assert_eq!(Some(got.as_str()), a.workdir.as_deref());
    // Hiding the entry in Settings only hides the menu item.
    let patch =
        serde_json::from_value(serde_json::json!({"openIn": {"hidden": ["files"]}})).unwrap();
    t.d.save_config(patch).unwrap();
    std::fs::remove_file(bin.path().join("got")).unwrap();
    t.d.open_files("SC-7", None).await.unwrap();
    assert!(bin.path().join("got").exists());
}

#[tokio::test]
async fn open_in_files_reveals_one_file() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let t = setup_with(|o| o.file_opener = Some(opener)).await;
    let a = t.d.new_job(req(&t, "SC-7")).await.unwrap();
    let wd = PathBuf::from(a.workdir.unwrap());
    std::fs::create_dir(wd.join("sub dir")).unwrap();
    std::fs::write(wd.join("sub dir/é.rs"), "x").unwrap();

    t.d.open_files("SC-7", Some("sub dir/é.rs")).await.unwrap();
    let file = wd.join("sub dir/é.rs").canonicalize().unwrap();
    let argv = xherd_daemon::open_in::reveal_argv(std::env::consts::OS, &file);
    let got = std::fs::read_to_string(bin.path().join("got")).unwrap();
    assert_eq!(got, argv[1..].join(" "));
}

#[tokio::test]
async fn open_in_refuses_what_is_not_a_file_of_the_worktree() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let t = setup_with(|o| o.file_opener = Some(opener)).await;
    let a = t.d.new_job(req(&t, "SC-7")).await.unwrap();
    let wd = PathBuf::from(a.workdir.unwrap());
    std::fs::create_dir(wd.join("sub")).unwrap();
    std::fs::write(wd.join("sub/a"), "x").unwrap();
    let outside = bin.path().join("outside");
    std::fs::write(&outside, "x").unwrap();
    std::os::unix::fs::symlink(&outside, wd.join("leak")).unwrap();

    let inside = wd.join("sub/a").to_string_lossy().into_owned();
    for path in [
        "",
        "sub",
        "missing",
        "leak",
        "../SC-7/sub/a",
        "sub/../sub/a",
        inside.as_str(),
    ] {
        let e = t.d.open_files("SC-7", Some(path)).await.unwrap_err();
        assert_eq!(e.code, "no_such_doc", "{path:?}");
        let e =
            t.d.open_targets("SC-7", true, Some(path))
                .await
                .unwrap_err();
        assert_eq!(e.code, "no_such_doc", "{path:?}");
    }
    assert!(!bin.path().join("got").exists());
    assert!(t.d.open_targets("SC-7", true, Some("sub/a")).await.is_ok());
}

#[tokio::test]
async fn open_in_files_reports_a_failing_opener() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 3);
    let t = setup_with(|o| o.file_opener = Some(opener)).await;
    t.d.new_job(req(&t, "SC-7")).await.unwrap();
    let e = t.d.open_files("SC-7", None).await.unwrap_err();
    assert_eq!(e.code, "open_failed");
    assert!(
        e.message.contains("exit 3") && e.message.contains("boom"),
        "{}",
        e.message
    );
    // An opener that cannot start is an io error.
    let t = setup_with(|o| o.file_opener = Some(vec!["/nonexistent/opener".into()])).await;
    t.d.new_job(req(&t, "SC-7")).await.unwrap();
    assert_eq!(t.d.open_files("SC-7", None).await.unwrap_err().code, "io");
}

#[tokio::test]
async fn open_in_files_is_native_only_and_needs_a_worktree() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let t = setup_with(|o| {
        o.file_opener = Some(opener.clone());
        o.sandbox = true;
    })
    .await;
    assert_eq!(
        t.d.open_files("SC-7", None).await.unwrap_err().code,
        "native_only"
    );
    assert!(!bin.path().join("got").exists());
    let t = setup_with(|o| o.file_opener = Some(opener)).await;
    t.d.new_job(req(&t, "SC-7")).await.unwrap();
    t.d.action(
        "SC-7",
        UserAction::Cancel {
            remove_worktree: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        t.d.open_files("SC-7", None).await.unwrap_err().code,
        "worktree_removed"
    );
}

/// An `auto` job may move to a plugin's flow in the same worktree, so the
/// plugin's commands are readable from the start.
#[tokio::test]
async fn an_auto_job_may_read_plugin_commands() {
    let seed = |home: &Path| {
        let dir = home.join("plugins/acme-sdd");
        std::fs::create_dir_all(dir.join("pack/commands")).unwrap();
        std::fs::write(
            dir.join("xherd-plugin.json"),
            r#"{"name": "acme-sdd", "kind": "flow", "version": "1.0.0", "data": {"flow": {"pack": "pack"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("pack/xherd-flow.yaml"),
            r#"
name: acme-sdd
version: 1.0.0
protocol: 1
specDir: private
install:
  claude-code:
    prefix: "/acme-sdd:"
    commands: { from: commands/*.md, to: "${CLAUDE_CONFIG_DIR:-~/.claude}/commands/acme-sdd/{name}.md", format: command }
    args: "$ARGUMENTS"
commands: { resume: "{prefix}resume", ask: "{prefix}ask {prompt}" }
flows:
  post:
    description: "One post."
    start: "{prefix}brief {key} {prompt}"
    stages:
      - { id: brief, role: spec, class: critical, gate: { docs: [spec.md] }, next: [{ run: "{prefix}resume" }] }
"#,
        )
        .unwrap();
        for p in ["rules", "brief", "ask", "resume"] {
            std::fs::write(dir.join(format!("pack/commands/{p}.md")), "# x\n").unwrap();
        }
    };
    let t = setup_seeded(seed, |_| {}).await;
    let mut r = req(&t, "SC-5");
    r.flow = Some("auto".into());
    let a = t.d.new_job(r).await.unwrap();
    let wt = PathBuf::from(a.workdir.unwrap());
    let settings = std::fs::read_to_string(wt.join(".claude/settings.local.json")).unwrap();
    assert!(settings.contains("commands/acme-sdd"), "{settings}");
    let md = std::fs::read_to_string(wt.join(".xherd/instructions.md")).unwrap();
    assert!(md.contains("(`--pack acme-sdd`)"), "{md}");
}

// ---- built-in agents (R-041a) ----

/// Start again on the same data root as the CLI does: with an `install_env`,
/// whose HOME is a scratch folder.
async fn restart_like_the_cli(t: &T, home: &Path) -> Daemon {
    let mut o = Options::new(t.fake.clone(), Arc::new(SystemClock));
    let h = home.to_string_lossy().into_owned();
    o.install_env = Some(Arc::new(move |k: &str| (k == "HOME").then(|| h.clone())));
    Daemon::start(Paths::at(t.home.path()), o).await.unwrap()
}

#[tokio::test]
async fn built_in_flows_get_their_agents_once_and_never_over_the_users() {
    let t = setup().await;
    let user = tempfile::tempdir().unwrap();
    let mine = t.d.create_agent(saved("coder")).await.unwrap().def;
    t.d.set_assignments("xherd", "feature", vec![assign("spec", "coder", false)])
        .await
        .unwrap();

    let d = restart_like_the_cli(&t, user.path()).await;
    // The user's flow is as it was, its empty stages included.
    let rows = d.assignments("xherd", "feature").await.unwrap();
    assert_eq!(rows, vec![assign("spec", &mine.id, false)]);
    // The Flows page can offer the built-in ones for it.
    let spec = &d.flow("xherd", "feature").await.unwrap().stages[0];
    assert_eq!(spec.built_in_agent.as_deref(), Some("xherd-architect"));
    // Every stage of the others has a built-in agent.
    for flow in ["auto", "plan", "quick", "bugfix"] {
        for s in d.flow("xherd", flow).await.unwrap().stages {
            assert!(s.assigned && s.broken.is_none(), "{flow}/{}", s.id);
            assert!(s.agent.unwrap().starts_with("xherd-"), "{flow}/{}", s.id);
        }
    }
    let agents = d.agents().await.unwrap();
    assert_eq!(agents.len(), 5);
    let built_in = agents.iter().find(|a| a.def.name == "xherd-coder").unwrap();
    assert_eq!(built_in.def.source.as_deref(), Some("xherd"));
    assert!(built_in.def.runtime.is_empty() && built_in.def.permission_mode.is_none());

    // What the user clears or edits stays so at the next start.
    d.set_assignments("xherd", "plan", vec![]).await.unwrap();
    let mut edited = built_in.def.clone();
    edited.instructions = Some("Mine.".into());
    d.update_agent("xherd-coder", edited).await.unwrap();
    drop(d);
    let d = restart_like_the_cli(&t, user.path()).await;
    assert!(d.assignments("xherd", "plan").await.unwrap().is_empty());
    assert_eq!(d.agents().await.unwrap().len(), 5);
    let kept = d.agent("xherd-coder").await.unwrap().def;
    assert_eq!(kept.instructions.as_deref(), Some("Mine."));
}

#[tokio::test]
async fn an_agent_on_the_default_runtime_follows_the_job() {
    let t = setup().await;
    let mut def = saved("anywhere");
    def.runtime = String::new();
    def.permission_mode = None;
    t.d.create_agent(def).await.unwrap();
    t.d.create_agent(saved("fixed")).await.unwrap();
    // It shares a flow with an agent on what is now the default runtime.
    t.d.set_assignments(
        "xherd",
        "plan",
        vec![
            assign("plan", "anywhere", false),
            assign("review", "fixed", false),
        ],
    )
    .await
    .unwrap();
    let mut r = req(&t, "A-1");
    r.ticket = None;
    r.flow = Some("plan".into());
    let j = t.d.new_job(r).await.unwrap();
    assert_eq!(j.runtime.as_deref(), Some("claude-code"));
    assert_eq!(j.agent().unwrap().runtime, "claude-code");
    // No mode of its own: Settings' one.
    assert_eq!(j.permission_mode, Some(PermissionMode::Edits));
}
