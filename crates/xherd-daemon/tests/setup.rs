//! Setting up a new worktree before the agent starts (#340, R2, R6-R8, R10).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use xherd_core::job::SetupState;
use xherd_core::new::NewJob;
use xherd_core::paths::Paths;
use xherd_core::profile::Profile;
use xherd_core::xap::{XapCall, XapCmd};
use xherd_core::{Job, Status};
use xherd_daemon::storage::{CleanupRequest, ItemState};
use xherd_daemon::*;

struct T {
    home: tempfile::TempDir,
    _ws: tempfile::TempDir,
    repo: tempfile::TempDir,
    d: Daemon,
    fake: Arc<FakeDriver>,
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

async fn daemon() -> T {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join(".gitignore"), ".env\n").unwrap();
    git(repo.path(), &["add", ".gitignore"]);
    git(repo.path(), &["commit", "-q", "-m", "base"]);
    std::fs::write(repo.path().join(".env"), "KEY=dev\n").unwrap();
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();
    std::fs::write(
        paths.secrets(),
        r#"{"github": {"token": "sentinel-secret-value"}}"#,
    )
    .unwrap();
    let fake = Arc::new(FakeDriver::default());
    let mut o = Options::new(fake.clone(), Arc::new(SystemClock));
    // Never the real Claude Code config: a fixture that trusts the workspace.
    let trust = home.path().join("claude.json");
    let trusted = serde_json::json!({"projects": {
        ws.path().to_string_lossy(): {"hasTrustDialogAccepted": true}
    }});
    std::fs::write(&trust, trusted.to_string()).unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    let d = Daemon::start(paths, o).await.unwrap();
    T {
        home,
        _ws: ws,
        repo,
        d,
        fake,
    }
}

async fn profile(t: &T, copy: &[&str], setup: &[&str]) -> Profile {
    let repo = std::fs::canonicalize(t.repo.path()).unwrap();
    t.d.create_profile(Profile {
        name: "Local".into(),
        matches: vec![repo.to_string_lossy().into_owned()],
        copy: copy.iter().map(|s| s.to_string()).collect(),
        setup: setup.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    })
    .await
    .unwrap()
}

async fn new_job(t: &T, name: &str) -> Job {
    let req: NewJob = NewJob {
        name: name.into(),
        ticket: None,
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
    };
    t.d.new_job(req).await.unwrap()
}

async fn wait(t: &T, name: &str, what: &str, ok: impl Fn(&Job) -> bool) -> Job {
    for _ in 0..500 {
        let job = t.d.action(name, UserAction::Get).await.unwrap();
        if ok(&job) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "{name} never {what}: {:?}",
        t.d.action(name, UserAction::Get).await
    );
}

fn started(t: &T) -> usize {
    let calls = t.fake.calls();
    calls.iter().filter(|c| c.starts_with("start ")).count()
}

fn worktree(job: &Job) -> PathBuf {
    PathBuf::from(job.workdir.clone().unwrap())
}

async fn events(t: &T, job: &Job) -> Vec<(String, Option<serde_json::Value>)> {
    t.d.store
        .events(&job.id, 200)
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.payload))
        .collect()
}

fn state(job: &Job) -> Option<SetupState> {
    job.setup.as_ref().map(|s| s.state)
}

#[tokio::test]
async fn the_session_starts_after_the_copy_and_the_commands() {
    let t = daemon().await;
    // The command sees the copy, has the port block and no job token; a
    // copied runtime settings file does not take xherd's hooks away.
    std::fs::create_dir(t.repo.path().join(".claude")).unwrap();
    std::fs::write(t.repo.path().join(".claude/settings.local.json"), "{}").unwrap();
    profile(
        &t,
        &[".env", ".claude", "missing.txt"],
        &[
            "cat .env >> ran && echo $XHERD_PORT_BASE:$XHERD_JOB_TOKEN >> ran",
            "echo second >> ran",
        ],
    )
    .await;
    let job = new_job(&t, "s-1").await;
    let job = wait(&t, &job.name, "finished setup", |j| {
        state(j) == Some(SetupState::Done) && j.session_since.is_some()
    })
    .await;
    assert_eq!(job.status, Status::Running);
    let setup = job.setup.clone().unwrap();
    assert_eq!((setup.index, setup.total, setup.step), (3, 3, None));
    assert_eq!(setup.warnings.len(), 1, "{:?}", setup.warnings);
    assert!(setup.warnings[0].contains("missing.txt"));
    let ran = std::fs::read_to_string(worktree(&job).join("ran")).unwrap();
    assert_eq!(
        ran,
        format!("KEY=dev\n{}:\nsecond\n", job.port_base.unwrap())
    );
    let hooks =
        std::fs::read_to_string(worktree(&job).join(".claude/settings.local.json")).unwrap();
    assert!(hooks.contains("session-start"), "{hooks}");
    assert_eq!(started(&t), 1);
    let kinds: Vec<String> = events(&t, &job).await.into_iter().map(|e| e.0).collect();
    for k in ["setup-started", "setup-done", "session-started"] {
        assert!(kinds.iter().any(|x| x == k), "{k} missing: {kinds:?}");
    }
}

#[tokio::test]
async fn a_failed_command_stops_the_job_and_retry_reads_the_profile_again() {
    let t = daemon().await;
    let mut p = profile(
        &t,
        &[],
        &[
            "echo out sentinel-secret-value; echo err >&2; exit 3",
            "touch never",
        ],
    )
    .await;
    let mut changes = t.d.hub.subscribe();
    let job = new_job(&t, "s-2").await;
    let job = wait(&t, &job.name, "failed", |j| j.status == Status::Error).await;
    let setup = job.setup.clone().unwrap();
    assert_eq!(setup.state, SetupState::Failed);
    assert_eq!((setup.index, setup.total), (1, 2));
    assert!(setup.step.unwrap().ends_with("exit 3"));
    assert_eq!(setup.output.unwrap(), "out ***\nerr\n");
    assert!(!worktree(&job).join("never").exists());
    assert_eq!(started(&t), 0);
    let failed = events(&t, &job)
        .await
        .into_iter()
        .find(|e| e.0 == "setup-failed")
        .unwrap();
    let payload = failed.1.unwrap();
    assert_eq!(payload["why"], "exit 3");
    assert!(payload.get("output").is_none());
    // The command may hold a token: the notice only numbers the step.
    let notice = loop {
        if let support::Change::Notify { text, .. } = changes.recv().await.unwrap() {
            break text;
        }
    };
    assert_eq!(notice, "s-2: setup failed at step 1 of 2 (exit 3)");

    let id = p.id.clone();
    p.setup = vec!["echo ok >> ran".into()];
    t.d.update_profile(&id, p).await.unwrap();
    t.d.action(&job.name, UserAction::Resume).await.unwrap();
    let job = wait(&t, &job.name, "finished setup", |j| {
        state(j) == Some(SetupState::Done) && j.session_since.is_some()
    })
    .await;
    let setup = job.setup.clone().unwrap();
    assert_eq!((setup.output, setup.total), (None, 1));
    assert_eq!(started(&t), 1);
    // The first prompt was kept for the session.
    assert!(job.next_prompt.is_some());

    // R7: a later session does not set up again.
    t.d.action(&job.name, UserAction::PauseNow).await.unwrap();
    t.d.action(&job.name, UserAction::Resume).await.unwrap();
    wait(&t, &job.name, "restarted", |j| j.status == Status::Running).await;
    assert_eq!(started(&t), 2);
    assert_eq!(
        std::fs::read_to_string(worktree(&job).join("ran")).unwrap(),
        "ok\n"
    );
}

#[tokio::test]
async fn the_hooks_are_written_again_after_the_commands() {
    let drop_hooks = "mkdir -p .claude && echo {} > .claude/settings.local.json";
    let last = format!("{drop_hooks}; exit 1");
    for (name, command, status) in [
        ("h-1", drop_hooks, Status::Running),
        ("h-2", last.as_str(), Status::Error),
    ] {
        let t = daemon().await;
        profile(&t, &[], &[command]).await;
        let job = new_job(&t, name).await;
        let job = wait(&t, &job.name, "ended setup", |j| {
            j.status == status && (j.session_since.is_some() || status == Status::Error)
        })
        .await;
        let hooks =
            std::fs::read_to_string(worktree(&job).join(".claude/settings.local.json")).unwrap();
        assert!(hooks.contains("session-start"), "{name}: {hooks}");
    }
}

#[tokio::test]
async fn a_refused_copy_stops_the_job() {
    let t = daemon().await;
    let outside = t.home.path().join("outside");
    std::fs::write(&outside, "x").unwrap();
    std::os::unix::fs::symlink(&outside, t.repo.path().join("link")).unwrap();
    profile(&t, &["link"], &["touch never"]).await;
    let job = new_job(&t, "s-3").await;
    let job = wait(&t, &job.name, "failed", |j| j.status == Status::Error).await;
    let setup = job.setup.clone().unwrap();
    assert_eq!(setup.step.as_deref(), Some("copy"));
    assert!(setup.output.unwrap().contains("link"));
    assert_eq!(started(&t), 0);
}

#[tokio::test]
async fn a_profile_without_copy_or_setup_starts_at_once() {
    let t = daemon().await;
    profile(&t, &[], &[]).await;
    let job = new_job(&t, "s-4").await;
    let job = wait(&t, &job.name, "started", |j| j.session_since.is_some()).await;
    assert_eq!(state(&job), Some(SetupState::Done));
    let kinds: Vec<String> = events(&t, &job).await.into_iter().map(|e| e.0).collect();
    assert!(!kinds.iter().any(|k| k == "setup-started"), "{kinds:?}");
}

#[tokio::test]
async fn export_and_import_keep_copy_and_setup() {
    let t = daemon().await;
    let mut p = profile(&t, &[".env"], &["make setup"]).await;
    p.teardown = vec!["make teardown".into()];
    let id = p.id.clone();
    t.d.update_profile(&id, p).await.unwrap();
    let exported = t.d.export_profiles().await.unwrap();
    let id = t.d.profiles().await.unwrap().remove(0).id;
    t.d.delete_profile(&id).await.unwrap();
    let import: xherd_daemon::profiles::Import = serde_json::from_value(exported).unwrap();
    t.d.import_profiles(import).await.unwrap();
    let p = t.d.profiles().await.unwrap().remove(0);
    assert_eq!(
        (p.copy, p.setup, p.teardown),
        (
            vec![".env".into()],
            vec!["make setup".into()],
            vec!["make teardown".into()]
        )
    );
}

/// A job whose setup sits in a command that leaves its process id behind.
async fn setting_up(t: &T, name: &str) -> (Job, String) {
    profile(t, &[], &["sleep 60 & echo $! > pid; wait"]).await;
    let job = new_job(t, name).await;
    let job = wait(t, &job.name, "set up", |j| {
        state(j) == Some(SetupState::Running) && j.workdir.is_some()
    })
    .await;
    let file = worktree(&job).join("pid");
    for _ in 0..500 {
        match std::fs::read_to_string(&file) {
            Ok(pid) if pid.ends_with('\n') => return (job, pid.trim().to_string()),
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    panic!("the command never started");
}

async fn gone(pid: &str) {
    for _ in 0..500 {
        let alive = std::process::Command::new("kill")
            .args(["-0", pid])
            .output()
            .unwrap();
        if !alive.status.success() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("process {pid} still runs");
}

#[tokio::test]
async fn cancel_and_pause_stop_the_running_command() {
    for (name, action, status) in [
        (
            "s-5",
            UserAction::Cancel {
                remove_worktree: false,
            },
            Status::Cancelled,
        ),
        ("s-6", UserAction::Pause, Status::Paused),
        ("s-7", UserAction::PauseNow, Status::Paused),
    ] {
        let t = daemon().await;
        let (job, pid) = setting_up(&t, name).await;
        let job = t.d.action(&job.name, action).await.unwrap();
        assert_eq!(job.status, status, "{name}");
        // No handoff is waited for, and the next start sets up again.
        assert_eq!(job.pause_requested_at, None);
        assert_eq!(state(&job), Some(SetupState::Pending));
        gone(&pid).await;
        assert_eq!(started(&t), 0);
        t.d.action(&job.name, UserAction::Resume).await.unwrap();
        wait(&t, &job.name, "set up again", |j| {
            state(j) == Some(SetupState::Running)
        })
        .await;
        t.d.action(&job.name, UserAction::PauseNow).await.unwrap();
    }
}

#[tokio::test]
async fn nothing_is_sent_or_checked_while_setting_up() {
    let t = daemon().await;
    let (job, _) = setting_up(&t, "s-8").await;
    let send = UserAction::Send { text: "hi".into() };
    let e = t.d.action(&job.name, send).await.unwrap_err();
    assert_eq!(e.code, "setting_up");
    t.d.reconcile().await;
    // Answered after the check: the actor takes its messages in order.
    let job = t.d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(job.status, Status::Running);
    assert_eq!(state(&job), Some(SetupState::Running));
    t.d.action(&job.name, UserAction::PauseNow).await.unwrap();
}

#[tokio::test]
async fn a_restart_fails_the_interrupted_setup() {
    let t = daemon().await;
    let (job, _) = setting_up(&t, "s-9").await;
    let o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    let d = Daemon::start(t.d.paths.clone(), o).await.unwrap();
    let after = d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(after.status, Status::Error);
    let setup = after.setup.unwrap();
    assert_eq!(setup.state, SetupState::Failed);
    assert_eq!(setup.output.as_deref(), Some("interrupted by a restart"));
    t.d.action(&job.name, UserAction::PauseNow).await.unwrap();
}

#[tokio::test]
async fn a_copied_file_is_refused_in_a_commit() {
    let t = daemon().await;
    std::fs::create_dir(t.repo.path().join("conf")).unwrap();
    std::fs::write(t.repo.path().join("conf/local.yml"), "key: dev\n").unwrap();
    profile(&t, &[".env", "conf"], &[]).await;
    let job = new_job(&t, "s-10").await;
    let job = wait(&t, &job.name, "started", |j| j.session_since.is_some()).await;
    let spec = worktree(&job).join(".xherd/spec");
    std::fs::write(
        spec.join("memory.md"),
        "## State\n## Decisions\n## Code map\n## Watch out\n",
    )
    .unwrap();
    // The file itself, a folder holding it and other spellings of both.
    let absolute = worktree(&job).join(".env").to_string_lossy().into_owned();
    for (i, file) in [
        "./.env",
        "conf",
        "conf/",
        "conf//local.yml",
        ".",
        "x/../.env",
        "conf/x/..",
        absolute.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        let e =
            t.d.xap(XapCall {
                job_id: job.id.clone(),
                id: format!("c{i}"),
                at: 1,
                cmd: XapCmd::CommitPropose {
                    id: "C01".into(),
                    subject: "Add it".into(),
                    message: None,
                    files: vec![file.into()],
                    tasks: Vec::new(),
                    needs_human: None,
                },
            })
            .await
            .unwrap_err();
        assert_eq!(e.code, "copied_file", "{file}: {e:?}");
    }
}

#[tokio::test]
async fn a_restored_worktree_is_set_up_again() {
    let t = daemon().await;
    // A negated rule beats the excludes file: git lists the copy as untracked.
    std::fs::write(t.repo.path().join(".gitignore"), ".env\n!local.yml\n").unwrap();
    git(t.repo.path(), &["commit", "-q", "-am", "negate"]);
    std::fs::write(t.repo.path().join("local.yml"), "key: dev\n").unwrap();
    profile(&t, &[".env", "local.yml"], &[]).await;
    let job = new_job(&t, "s-11").await;
    let job = wait(&t, &job.name, "started", |j| j.session_since.is_some()).await;
    let g = xherd_git::Git::new("git");
    let dest = t.home.path().join("out");
    let made = backup::create(&t.d.paths, t._ws.path(), &t.d.store, &g, &dest, "test", 1)
        .await
        .unwrap();
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let paths = Paths::at(data.path());
    let opts = backup::RestoreOptions {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    // The branch can be checked out once: the old worktree goes first.
    let old = job.workdir.clone().unwrap();
    git(t.repo.path(), &["worktree", "remove", "--force", &old]);
    let r = backup::restore(&paths, &g, &made.path, &opts, 2)
        .await
        .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let store = xherd_store::Store::open(&paths.db(), &paths.backups()).unwrap();
    let back = store.get_job(&job.id).await.unwrap().unwrap();
    assert_eq!(state(&back), Some(SetupState::Pending));
    let restored = PathBuf::from(back.workdir.unwrap());
    assert!(restored.join(".xherd").is_dir());
    assert!(!restored.join(".xherd/excludes").exists());
    assert!(!restored.join("local.yml").exists(), "a copy was backed up");

    // The session limit does not count the session from before the backup.
    drop(store);
    let (mut cfg, _) = xherd_core::config::Config::load(&paths.config()).unwrap();
    cfg.max_session_minutes = 30;
    cfg.save(&paths.config()).unwrap();
    let later = xherd_core::now_ms() + 3_600_000;
    let o = Options::new(
        Arc::new(FakeDriver::default()),
        Arc::new(ManualClock::new(later)),
    );
    let d = Daemon::start(paths, o).await.unwrap();
    let mut p = d.profiles().await.unwrap().remove(0);
    p.setup = vec!["sleep 60".into()];
    let id = p.id.clone();
    d.update_profile(&id, p).await.unwrap();
    d.action(&job.name, UserAction::Resume).await.unwrap();
    for i in 0.. {
        let j = d.action(&job.name, UserAction::Get).await.unwrap();
        if state(&j) == Some(SetupState::Running) {
            break;
        }
        assert!(i < 500, "setup never started: {j:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    d.sup.tick(TickKind::SessionLimit);
    // Answered after the tick: the actor takes its messages in order.
    let after = d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(after.status, Status::Running);
    assert_eq!(state(&after), Some(SetupState::Running));
    d.action(&job.name, UserAction::PauseNow).await.unwrap();
}

/// A profile with teardown commands and a started job that uses it.
async fn torn(t: &T, name: &str, teardown: &[&str]) -> (Profile, Job) {
    let mut p = profile(t, &[], &[]).await;
    p.teardown = teardown.iter().map(|s| s.to_string()).collect();
    let id = p.id.clone();
    let p = t.d.update_profile(&id, p).await.unwrap();
    let job = new_job(t, name).await;
    let job = wait(t, &job.name, "started", |j| j.session_since.is_some()).await;
    (p, job)
}

fn teardown_state(job: &Job) -> Option<SetupState> {
    job.teardown.as_ref().map(|s| s.state)
}

const CANCEL_AND_REMOVE: UserAction = UserAction::Cancel {
    remove_worktree: true,
};

fn remove(skip_teardown: bool) -> UserAction {
    UserAction::RemoveWorktree { skip_teardown }
}

async fn removed(t: &T, job: &Job) -> Job {
    wait(t, &job.name, "removed", |j| j.worktree_removed_at.is_some()).await
}

async fn pid_in(file: &Path) -> String {
    for _ in 0..500 {
        match std::fs::read_to_string(file) {
            Ok(pid) if pid.ends_with('\n') => return pid.trim().to_string(),
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    panic!("the command never started");
}

#[tokio::test]
async fn teardown_runs_in_order_before_the_worktree_is_removed() {
    let t = daemon().await;
    let out = t.home.path().join("out").to_string_lossy().into_owned();
    let go = t.home.path().join("go");
    let first = format!(
        "while [ ! -e '{}' ]; do sleep 0.02; done; echo \"$XHERD_JOB_ID:$XHERD_PORT_BASE:$XHERD_JOB_TOKEN\" >> '{out}'",
        go.display()
    );
    // The second command runs in the worktree, still there.
    let second = format!("cat .gitignore >> '{out}'");
    let (_, job) = torn(&t, "t-1", &[&first, &second]).await;

    // The request returns while the first command still runs.
    let job = t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    assert_eq!(job.status, Status::Cancelled);
    assert_eq!(teardown_state(&job), Some(SetupState::Running));
    assert_eq!(job.worktree_removed_at, None);
    let step = job.teardown.clone().unwrap();
    assert_eq!((step.index, step.total), (1, 2));
    assert_eq!(step.step.as_deref(), Some(first.as_str()));
    // Asking again changes nothing.
    let again = t.d.action(&job.name, remove(false)).await.unwrap();
    assert_eq!(again.teardown, job.teardown);

    std::fs::write(&go, "").unwrap();
    let job = removed(&t, &job).await;
    assert_eq!(teardown_state(&job), Some(SetupState::Done));
    assert_eq!(job.teardown.clone().unwrap().output, None);
    assert!(!worktree(&job).exists());
    let ran = std::fs::read_to_string(&out).unwrap();
    assert_eq!(ran, format!("{}::\n.env\n", job.id));
    let kinds: Vec<String> = events(&t, &job).await.into_iter().map(|e| e.0).collect();
    for k in ["teardown-started", "teardown-done", "worktree-removed"] {
        assert!(kinds.iter().any(|x| x == k), "{k} missing: {kinds:?}");
    }
}

#[tokio::test]
async fn a_failed_teardown_keeps_the_worktree_and_can_run_again() {
    let t = daemon().await;
    let (mut p, job) = torn(
        &t,
        "t-2",
        &["echo sentinel-secret-value; exit 4", "touch never"],
    )
    .await;
    let mut changes = t.d.hub.subscribe();
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    let job = wait(&t, &job.name, "failed", |j| {
        teardown_state(j) == Some(SetupState::Failed)
    })
    .await;
    assert_eq!(job.status, Status::Cancelled);
    assert_eq!(job.worktree_removed_at, None);
    let failed = job.teardown.clone().unwrap();
    assert_eq!((failed.index, failed.total), (1, 2));
    assert_eq!(failed.output.as_deref(), Some("***\n"));
    assert!(!worktree(&job).join("never").exists());
    let event = events(&t, &job)
        .await
        .into_iter()
        .find(|e| e.0 == "teardown-failed")
        .unwrap();
    let payload = event.1.unwrap();
    assert_eq!(payload["why"], "exit 4");
    assert!(payload.get("output").is_none());
    let notice = loop {
        if let support::Change::Notify { text, .. } = changes.recv().await.unwrap() {
            break text;
        }
    };
    assert_eq!(notice, "t-2: teardown failed at step 1 of 2 (exit 4)");

    // Again, with the profile as it is now.
    let id = p.id.clone();
    p.teardown = vec!["true".into()];
    t.d.update_profile(&id, p).await.unwrap();
    t.d.action(&job.name, remove(false)).await.unwrap();
    let job = removed(&t, &job).await;
    let done = job.teardown.unwrap();
    assert_eq!(
        (done.state, done.total, done.output),
        (SetupState::Done, 1, None)
    );
}

#[tokio::test]
async fn a_failed_teardown_can_be_skipped() {
    let t = daemon().await;
    let (_, job) = torn(&t, "t-3", &["exit 1"]).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    wait(&t, &job.name, "failed", |j| {
        teardown_state(j) == Some(SetupState::Failed)
    })
    .await;
    let job = t.d.action(&job.name, remove(true)).await.unwrap();
    assert!(job.worktree_removed_at.is_some());
    assert_eq!(job.teardown, None);
    assert!(!worktree(&job).exists());
    let kinds: Vec<String> = events(&t, &job).await.into_iter().map(|e| e.0).collect();
    assert!(kinds.iter().any(|k| k == "teardown-skipped"), "{kinds:?}");
}

#[tokio::test]
async fn skipping_ends_a_running_teardown() {
    let t = daemon().await;
    let file = t.home.path().join("pid");
    let command = format!("sleep 60 & echo $! > '{}'; wait", file.display());
    let (_, job) = torn(&t, "t-4", &[&command]).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    let pid = pid_in(&file).await;
    let job = t.d.action(&job.name, remove(true)).await.unwrap();
    assert!(job.worktree_removed_at.is_some());
    assert_eq!(job.teardown, None);
    gone(&pid).await;
}

#[tokio::test]
async fn teardown_is_not_run_without_a_folder() {
    let t = daemon().await;
    let out = t.home.path().join("out");
    let command = format!("touch '{}'", out.display());
    let (_, job) = torn(&t, "t-5", &[&command]).await;
    t.d.action(
        &job.name,
        UserAction::Cancel {
            remove_worktree: false,
        },
    )
    .await
    .unwrap();
    std::fs::remove_dir_all(worktree(&job)).unwrap();
    let job = t.d.action(&job.name, remove(false)).await.unwrap();
    assert!(job.worktree_removed_at.is_some());
    let warnings = job.teardown.unwrap().warnings;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(!out.exists());
}

#[tokio::test]
async fn a_profile_without_teardown_removes_at_once() {
    let t = daemon().await;
    let (_, job) = torn(&t, "t-6", &[]).await;
    let job = t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    assert!(job.worktree_removed_at.is_some());
    assert_eq!(job.teardown, None);
}

#[tokio::test]
async fn resume_and_actions_wait_for_teardown() {
    let t = daemon().await;
    let file = t.home.path().join("pid");
    let go = t.home.path().join("go");
    let command = format!(
        "echo $$ > '{}'; while [ ! -e '{}' ]; do sleep 0.02; done; exit 1",
        file.display(),
        go.display()
    );
    let (mut p, job) = torn(&t, "t-7", &[&command]).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    pid_in(&file).await;
    for action in [
        UserAction::Resume,
        UserAction::ActionRun {
            id: "test".into(),
            approve: true,
            port_base: None,
        },
        UserAction::ActionRestart {
            id: "test".into(),
            approve: true,
        },
    ] {
        let e = t.d.action(&job.name, action).await.unwrap_err();
        assert_eq!(e.code, "teardown_running");
    }

    std::fs::write(&go, "").unwrap();
    wait(&t, &job.name, "failed", |j| {
        teardown_state(j) == Some(SetupState::Failed)
    })
    .await;
    // What teardown dropped is created again.
    let id = p.id.clone();
    p.setup = vec!["echo again >> ran".into()];
    t.d.update_profile(&id, p).await.unwrap();
    t.d.action(&job.name, UserAction::Resume).await.unwrap();
    let job = wait(&t, &job.name, "set up again", |j| {
        state(j) == Some(SetupState::Done) && j.status == Status::Running
    })
    .await;
    assert_eq!(job.teardown, None);
    assert_eq!(
        std::fs::read_to_string(worktree(&job).join("ran")).unwrap(),
        "again\n"
    );
}

#[tokio::test]
async fn a_restart_fails_the_interrupted_teardown() {
    let t = daemon().await;
    let file = t.home.path().join("pid");
    let command = format!("sleep 60 & echo $! > '{}'; wait", file.display());
    let (_, job) = torn(&t, "t-8", &[&command]).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    pid_in(&file).await;
    let o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    let d = Daemon::start(t.d.paths.clone(), o).await.unwrap();
    let after = d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(teardown_state(&after), Some(SetupState::Failed));
    assert_eq!(after.worktree_removed_at, None);
    assert_eq!(
        after.teardown.unwrap().output.as_deref(),
        Some("interrupted by a restart")
    );
    // Ends the first daemon's command.
    t.d.action(&job.name, remove(true)).await.unwrap();
}

/// `git worktree lock` or `unlock`: a locked worktree cannot be removed.
fn worktree_lock(t: &T, job: &Job, verb: &str) {
    let wd = worktree(job).to_string_lossy().into_owned();
    git(t.repo.path(), &["worktree", verb, &wd]);
}

#[tokio::test]
async fn a_failed_removal_does_not_run_teardown_again() {
    let t = daemon().await;
    let out = t.home.path().join("out");
    let command = format!("echo ran >> '{}'", out.display());
    let (_, job) = torn(&t, "l-1", &[&command]).await;
    worktree_lock(&t, &job, "lock");
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    let job = wait(&t, &job.name, "not removed", |j| {
        j.teardown.as_ref().is_some_and(|s| s.output.is_some())
    })
    .await;
    assert_eq!(teardown_state(&job), Some(SetupState::Done));
    assert_eq!(job.worktree_removed_at, None);

    worktree_lock(&t, &job, "unlock");
    let job = t.d.action(&job.name, remove(false)).await.unwrap();
    assert!(job.worktree_removed_at.is_some());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "ran\n");
}

#[tokio::test]
async fn a_skip_whose_removal_fails_still_sets_up_again() {
    let t = daemon().await;
    let (mut p, job) = torn(&t, "l-2", &["exit 1"]).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    wait(&t, &job.name, "failed", |j| {
        teardown_state(j) == Some(SetupState::Failed)
    })
    .await;
    worktree_lock(&t, &job, "lock");
    let e = t.d.action(&job.name, remove(true)).await.unwrap_err();
    assert_eq!(e.code, "git");
    let kept = t.d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(teardown_state(&kept), Some(SetupState::Done));
    assert_eq!(kept.teardown.unwrap().output, Some(e.message));

    let id = p.id.clone();
    p.setup = vec!["echo again >> ran".into()];
    t.d.update_profile(&id, p).await.unwrap();
    t.d.action(&job.name, UserAction::Resume).await.unwrap();
    let job = wait(&t, &job.name, "set up again", |j| {
        state(j) == Some(SetupState::Done) && j.status == Status::Running
    })
    .await;
    assert_eq!(job.teardown, None);
    assert!(worktree(&job).join("ran").exists());
}

#[tokio::test]
async fn cancel_during_setup_still_runs_teardown() {
    let t = daemon().await;
    let out = t.home.path().join("out");
    let pid = t.home.path().join("pid");
    let slow = format!("sleep 60 & echo $! > '{}'; wait", pid.display());
    let mut p = profile(&t, &[], &[&slow]).await;
    p.teardown = vec![format!("touch '{}'", out.display())];
    let id = p.id.clone();
    t.d.update_profile(&id, p).await.unwrap();
    let job = new_job(&t, "l-3").await;
    let pid = pid_in(&pid).await;
    t.d.action(&job.name, CANCEL_AND_REMOVE).await.unwrap();
    let job = removed(&t, &job).await;
    assert_eq!(teardown_state(&job), Some(SetupState::Done));
    assert!(out.exists());
    gone(&pid).await;
}

/// The items of a cleanup once the run is over.
async fn cleaned(t: &T, req: CleanupRequest) -> Vec<(ItemState, Option<&'static str>)> {
    t.d.start_cleanup(req).await.unwrap();
    for _ in 0..500 {
        let run = t.d.cleanup_status().unwrap();
        if run.finished_at.is_some() {
            return run.items.into_iter().map(|i| (i.state, i.code)).collect();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the cleanup never finished");
}

async fn cancel(t: &T, job: &Job) {
    let keep = UserAction::Cancel {
        remove_worktree: false,
    };
    t.d.action(&job.name, keep).await.unwrap();
}

#[tokio::test]
async fn cleanup_waits_for_teardown_and_goes_on_after_a_failure() {
    let t = daemon().await;
    let command = "sleep 0.2; [ \"$XHERD_JOB_ID\" != \"$(cat .fail 2>/dev/null)\" ]";
    let (_, bad) = torn(&t, "c-1", &[command]).await;
    let good = new_job(&t, "c-2").await;
    let good = wait(&t, &good.name, "started", |j| j.session_since.is_some()).await;
    std::fs::write(worktree(&bad).join(".fail"), &bad.id).unwrap();
    cancel(&t, &bad).await;
    cancel(&t, &good).await;

    let items = cleaned(
        &t,
        CleanupRequest {
            worktrees: vec![bad.id.clone(), good.id.clone()],
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        items,
        [
            (ItemState::Failed, Some("teardown_failed")),
            (ItemState::Done, None)
        ]
    );
    assert!(worktree(&bad).exists());
    assert!(!worktree(&good).exists());
}

#[tokio::test]
async fn a_job_is_deleted_only_after_its_teardown_succeeds() {
    let t = daemon().await;
    let out = t.home.path().join("out");
    let ok = t.home.path().join("ok");
    let command = format!(
        "sleep 0.2; [ -e '{}' ] && echo ran >> '{}'",
        ok.display(),
        out.display()
    );
    let (_, job) = torn(&t, "d-1", &[&command]).await;
    cancel(&t, &job).await;

    let e = t.d.delete_job(&job.id).await.unwrap_err();
    assert_eq!(e.code, "teardown_failed");
    let kept = t.d.action(&job.name, UserAction::Get).await.unwrap();
    assert_eq!(teardown_state(&kept), Some(SetupState::Failed));
    assert!(worktree(&job).exists());

    std::fs::write(&ok, "").unwrap();
    t.d.delete_job(&job.id).await.unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "ran\n");
    assert!(!worktree(&job).exists());
    let e = t.d.action(&job.id, UserAction::Get).await.unwrap_err();
    assert_eq!(e.code, "unknown_job");
}

#[tokio::test]
async fn skipping_lets_a_waiting_cleanup_finish() {
    let t = daemon().await;
    let file = t.home.path().join("pid");
    let command = format!("sleep 60 & echo $! > '{}'; wait", file.display());
    let (_, job) = torn(&t, "c-3", &[&command]).await;
    cancel(&t, &job).await;
    let req = CleanupRequest {
        delete: vec![job.id.clone()],
        ..Default::default()
    };
    let (items, ()) = tokio::join!(cleaned(&t, req), async {
        let pid = pid_in(&file).await;
        t.d.action(&job.name, remove(true)).await.unwrap();
        gone(&pid).await;
    });
    assert_eq!(items, [(ItemState::Done, None)]);
}
