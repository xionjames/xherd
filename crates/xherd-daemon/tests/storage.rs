//! Settings › Storage: the report of what the worktrees and xherd's data take
//! on disk (R2..R5, R8, R9). Local git only; the repository's `origin` is a
//! bare repository in a temp folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use xherd_core::paths::Paths;
use xherd_core::{Job, Status};
use xherd_daemon::storage::{CleanupKind, CleanupRequest, ItemState};
use xherd_daemon::*;
use xherd_store::Store;

struct T {
    home: tempfile::TempDir,
    _ws: tempfile::TempDir,
    _origin: tempfile::TempDir,
    d: Daemon,
    ids: Vec<(String, String)>,
}

impl T {
    fn id(&self, name: &str) -> &str {
        &self.ids.iter().find(|(n, _)| n == name).unwrap().1
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn job(name: &str, status: Status, repo: &Path, wt: &Path) -> Job {
    let mut a = Job::new(name, 1);
    a.status = status;
    a.workdir = Some(wt.to_string_lossy().into_owned());
    a.repo = Some(repo.to_string_lossy().into_owned());
    a.base = Some("main".into());
    a.branch = name.into();
    a
}

/// A clone `repos/acme` with an origin, and in `worktrees/acme/`:
/// - `done`: done, an unpushed commit and an untracked file (30 kB), 3 bytes of
///   action logs;
/// - `live`: paused, an untracked file (20 kB);
/// - `clean`: cancelled, its branch pushed, nothing changed;
/// - `gone`: done, worktree removed, 7 bytes of chat and 5 of action logs;
/// - `stray`: a folder no job points to (3 bytes), and a symbolic link.
async fn setup() -> T {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let repo = ws.path().join("repos/acme");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&repo, &["add", "base.txt"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    git(
        &repo,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);

    let wts = ws.path().join("worktrees/acme");
    let add = |name: &str| {
        let wt = wts.join(name);
        git(
            &repo,
            &["worktree", "add", "-q", "-b", name, wt.to_str().unwrap()],
        );
        wt
    };
    let done = add("done");
    std::fs::write(done.join("feature.rs"), "feature\n").unwrap();
    git(&done, &["add", "feature.rs"]);
    git(&done, &["commit", "-q", "-m", "feature"]);
    std::fs::write(done.join("blob"), vec![0u8; 30_000]).unwrap();
    let live = add("live");
    std::fs::write(live.join("blob"), vec![0u8; 20_000]).unwrap();
    let clean = add("clean");
    git(&repo, &["push", "-q", "-u", "origin", "clean"]);
    std::fs::create_dir_all(wts.join("stray")).unwrap();
    std::fs::write(wts.join("stray/x"), b"123").unwrap();
    std::os::unix::fs::symlink(origin.path(), wts.join("link")).unwrap();

    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let cfg = xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    cfg.save(&paths.config()).unwrap();

    let mut a_done = job("done", Status::Done, &repo, &done);
    a_done.status_since = 222;
    let mut a_live = job("live", Status::Paused, &repo, &live);
    a_live.last_activity = 333;
    let a_clean = job("clean", Status::Cancelled, &repo, &clean);
    let mut a_gone = job("gone", Status::Done, &repo, &wts.join("gone"));
    a_gone.status_since = 111;
    a_gone.worktree_removed_at = Some(111);
    std::fs::create_dir_all(paths.chat_dir(&a_gone.id)).unwrap();
    std::fs::write(paths.chat_dir(&a_gone.id).join("events.jsonl"), b"1234567").unwrap();
    let logs = paths.action_log(&a_gone.id, "dev");
    std::fs::create_dir_all(logs.parent().unwrap()).unwrap();
    std::fs::write(&logs, b"12345").unwrap();
    let logs = paths.action_log(&a_done.id, "dev");
    std::fs::create_dir_all(logs.parent().unwrap()).unwrap();
    std::fs::write(&logs, b"123").unwrap();
    std::fs::write(paths.backups().join("b.tar"), vec![0u8; 100]).unwrap();
    let mut ids = Vec::new();
    {
        let store = Store::open(&paths.db(), &paths.backups()).unwrap();
        for a in [&a_done, &a_live, &a_clean, &a_gone] {
            store.put_job(a).await.unwrap();
            ids.push((a.name.clone(), a.id.clone()));
        }
    }

    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    // Never the real Claude Code config: a fixture that trusts the workspace.
    let trust = home.path().join("claude.json");
    std::fs::write(
        &trust,
        serde_json::json!({"projects": {ws.path().to_string_lossy(): {"hasTrustDialogAccepted": true}}})
            .to_string(),
    )
    .unwrap();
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
        _origin: origin,
        d,
        ids,
    }
}

#[tokio::test]
async fn report_lists_worktrees_with_flags_largest_first() {
    let t = setup().await;
    let r = t.d.storage_report().await.unwrap();
    assert!(!r.timed_out);
    let names: Vec<&str> = r.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["done", "live", "clean", "gone"]);
    let row = |name: &str| r.jobs.iter().find(|j| j.name == name).unwrap();

    let done = row("done");
    assert_eq!(done.job, t.id("done"));
    assert_eq!(done.repo.as_deref(), Some("acme"));
    assert!(done.worktree && done.ended);
    assert!(done.size.bytes >= 30_000 && !done.size.partial);
    // The job's chat and action logs are counted apart from the worktree (R1).
    assert_eq!((done.logs.bytes, done.logs.partial), (3, false));
    assert_eq!(done.since, 222);
    assert_eq!(
        (done.dirty, done.not_on_origin, done.no_origin),
        (Some(true), Some(1), Some(false))
    );

    // Not ended (R8): listed with its size, last activity as its age.
    let live = row("live");
    assert!(live.worktree && !live.ended);
    assert!(live.size.bytes >= 20_000);
    assert_eq!(live.since, 333);
    assert_eq!(live.dirty, Some(true));

    // Pushed through its tracking branch, nothing changed.
    let clean = row("clean");
    assert_eq!(clean.status, Status::Cancelled);
    assert_eq!(
        (clean.dirty, clean.not_on_origin, clean.no_origin),
        (Some(false), Some(0), Some(false))
    );

    // Worktree removed: nothing but its chat and action logs, no flags.
    let gone = row("gone");
    assert!(!gone.worktree && gone.ended);
    assert_eq!((gone.size.bytes, gone.size.partial), (0, false));
    assert_eq!((gone.logs.bytes, gone.logs.partial), (12, false));
    assert_eq!(gone.since, 111);
    assert_eq!(
        (gone.dirty, gone.not_on_origin, gone.no_origin),
        (None, None, None)
    );
}

#[tokio::test]
async fn report_lists_unknown_folders_and_xherd_data() {
    let t = setup().await;
    let r = t.d.storage_report().await.unwrap();

    // The stray folder; not the job worktrees, not the symbolic link (R9).
    assert_eq!(r.unknown.len(), 1, "{:?}", r.unknown);
    let stray = &r.unknown[0];
    assert_eq!(stray.repo, "acme");
    assert!(
        stray.path.ends_with("worktrees/acme/stray"),
        "{}",
        stray.path
    );
    assert_eq!(stray.size.bytes, 3);

    // xherd's own data (R4).
    assert_eq!(PathBuf::from(&r.data.root), t.home.path());
    assert!(r.data.database.bytes > 0);
    assert_eq!(r.data.backups.bytes, 100);
    assert_eq!(r.data.chat.bytes, 7);
    assert_eq!(r.data.action_logs.bytes, 8);
    // `config.json` and the trust fixture, at least; never the parts above.
    let config = std::fs::metadata(t.home.path().join("config.json"))
        .unwrap()
        .len();
    assert!(r.data.other.bytes >= config);
    assert!(r.data.other.bytes < r.data.database.bytes + config + 100_000);
    assert!(r.repos.path.ends_with("repos"));
    assert!(r.repos.size.bytes > 0);
    assert!(r.cleanup.is_none());

    // The report is camelCase JSON.
    let v = serde_json::to_value(&r).unwrap();
    assert!(v["jobs"][0]["notOnOrigin"].is_number());
    assert!(v["data"]["actionLogs"]["bytes"].is_number());
    assert!(v["measuredAt"].is_number());
    assert!(v["cleanup"].is_null());
}

#[tokio::test]
async fn delete_job_removes_worktree_row_and_logs() {
    let t = setup().await;
    let mut hub = t.d.hub.subscribe();
    let paths = Paths::at(t.home.path());
    let done_wt = PathBuf::from(
        t.d.action(t.id("done"), UserAction::Get)
            .await
            .unwrap()
            .workdir
            .unwrap(),
    );

    // A job that has not ended is refused, and nothing is touched.
    let e = t.d.delete_job(t.id("live")).await.unwrap_err();
    assert_eq!(e.code, "not_allowed");

    // Done with its worktree on disk: the worktree goes first.
    t.d.delete_job(t.id("done")).await.unwrap();
    assert!(!done_wt.exists());
    // Done, worktree already removed: the chat and action logs go.
    t.d.delete_job(t.id("gone")).await.unwrap();
    assert!(!paths.chat_dir(t.id("gone")).exists());
    assert!(!paths.root.join("action-logs").join(t.id("gone")).exists());

    let left: Vec<String> =
        t.d.store
            .list_jobs()
            .await
            .unwrap()
            .into_iter()
            .map(|j| j.name)
            .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.contains(&"live".to_string()) && left.contains(&"clean".to_string()));
    // The supervisor forgot them too.
    let e = t.d.action(t.id("done"), UserAction::Get).await.unwrap_err();
    assert_eq!(e.code, "unknown_job");
    let e = t.d.delete_job(t.id("gone")).await.unwrap_err();
    assert_eq!(e.code, "unknown_job");

    let mut deleted = Vec::new();
    while let Ok(c) = hub.try_recv() {
        if let support::Change::JobDeleted { job_id } = c {
            deleted.push(job_id);
        }
    }
    assert_eq!(deleted, [t.id("done"), t.id("gone")]);
    let v = serde_json::to_value(support::Change::JobDeleted {
        job_id: "j1".into(),
    })
    .unwrap();
    assert_eq!(v, serde_json::json!({"type": "job-deleted", "jobId": "j1"}));
}

#[tokio::test]
async fn cleanup_has_no_item_limit() {
    let t = setup().await;
    let ids: Vec<String> = (0..201).map(|i| format!("nope-{i}")).collect();
    let run =
        t.d.start_cleanup(CleanupRequest {
            delete: ids,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(run.items.len(), 201);
    let run = loop {
        let r = t.d.cleanup_status().unwrap();
        if r.finished_at.is_some() {
            break r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    // Each unknown id fails on its own.
    assert!(run.items.iter().all(|i| i.state == ItemState::Failed));
}

#[tokio::test]
async fn cleanup_with_keep_unsaved_leaves_unsaved_work() {
    let t = setup().await;
    let wts = t._ws.path().join("worktrees/acme");
    // Git cannot tell about `live` any more.
    std::fs::write(wts.join("live/.git"), "gitdir: /nope\n").unwrap();
    let req: CleanupRequest = serde_json::from_value(serde_json::json!({
        "worktrees": [t.id("clean"), t.id("live")],
        "delete": [t.id("done"), t.id("gone")],
        "keepUnsaved": true,
    }))
    .unwrap();
    t.d.start_cleanup(req).await.unwrap();
    let run = loop {
        let r = t.d.cleanup_status().unwrap();
        if r.finished_at.is_some() {
            break r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    let state = |name: &str| {
        let i = run.items.iter().find(|i| i.target == t.id(name)).unwrap();
        (i.state, i.code)
    };
    assert_eq!(state("done"), (ItemState::Failed, Some("unsaved")));
    assert_eq!(state("live"), (ItemState::Failed, Some("unsaved")));
    assert_eq!(state("clean"), (ItemState::Done, None));
    // No worktree on disk: nothing to lose.
    assert_eq!(state("gone"), (ItemState::Done, None));
    assert!(wts.join("done/blob").exists() && wts.join("live/blob").exists());
    assert!(!wts.join("clean").exists());
    let done = t.d.action(t.id("done"), UserAction::Get).await.unwrap();
    assert!(done.worktree_removed_at.is_none());
}

#[tokio::test]
async fn cleanup_runs_in_the_background_item_by_item() {
    let t = setup().await;
    let paths = Paths::at(t.home.path());
    let ws = t._ws.path().to_path_buf();
    let repo = ws.join("repos/acme");
    let wts = ws.join("worktrees/acme");
    // A git worktree no job knows: removed through its repository.
    let orphan = wts.join("orphan");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "orphan",
            orphan.to_str().unwrap(),
        ],
    );
    let outside = tempfile::tempdir().unwrap();
    let clean_wt = wts.join("clean");
    let clean_log = paths.action_log(t.id("clean"), "dev");
    std::fs::create_dir_all(clean_log.parent().unwrap()).unwrap();
    std::fs::write(&clean_log, b"1").unwrap();

    // An empty request is refused.
    let e =
        t.d.start_cleanup(CleanupRequest::default())
            .await
            .unwrap_err();
    assert_eq!(e.code, "bad_cleanup");

    let s = |p: &Path| p.to_string_lossy().into_owned();
    let run =
        t.d.start_cleanup(CleanupRequest {
            // `done` is in both lists: it is deleted.
            worktrees: vec![t.id("clean").into(), t.id("done").into()],
            delete: vec![
                t.id("done").into(),
                t.id("gone").into(),
                t.id("live").into(),
            ],
            folders: vec![
                s(&wts.join("stray")),
                s(&orphan),
                s(&wts.join("link")),
                s(&clean_wt),
                s(outside.path()),
            ],
            ..Default::default()
        })
        .await
        .unwrap();
    let kinds: Vec<(CleanupKind, &str)> = run
        .items
        .iter()
        .map(|i| (i.kind, i.label.as_str()))
        .collect();
    assert_eq!(
        kinds[..4],
        [
            (CleanupKind::Worktree, "clean"),
            (CleanupKind::Delete, "done"),
            (CleanupKind::Delete, "gone"),
            (CleanupKind::Delete, "live"),
        ]
    );
    assert_eq!(kinds[4], (CleanupKind::Folder, "acme/stray"));
    assert_eq!(run.items.len(), 9);

    // One at a time.
    let e =
        t.d.start_cleanup(CleanupRequest {
            delete: vec![t.id("clean").into()],
            ..Default::default()
        })
        .await;
    if let Err(e) = e {
        assert_eq!(e.code, "cleanup_running");
    } else {
        panic!("a second run started while one was running");
    }

    let run = loop {
        let r = t.d.cleanup_status().unwrap();
        if r.finished_at.is_some() {
            break r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    let state = |target: &str| {
        let i = run.items.iter().find(|i| i.target == target).unwrap();
        (i.state, i.code)
    };
    assert_eq!(state(t.id("clean")), (ItemState::Done, None));
    assert_eq!(state(t.id("done")), (ItemState::Done, None));
    assert_eq!(state(t.id("gone")), (ItemState::Done, None));
    assert_eq!(
        state(t.id("live")),
        (ItemState::Failed, Some("not_allowed"))
    );
    assert_eq!(state(&s(&wts.join("stray"))), (ItemState::Done, None));
    assert_eq!(state(&s(&orphan)), (ItemState::Done, None));
    // A symbolic link, a job's worktree (even once removed by this run) and a
    // folder outside the worktrees folder are refused.
    assert_eq!(state(&s(&wts.join("link"))).0, ItemState::Failed);
    assert_eq!(state(&s(&clean_wt)).0, ItemState::Failed);
    assert_eq!(
        state(&s(outside.path())),
        (ItemState::Failed, Some("not_allowed"))
    );
    assert!(outside.path().exists());
    assert!(std::fs::symlink_metadata(wts.join("link")).is_ok());

    assert!(!clean_wt.exists() && !wts.join("stray").exists() && !orphan.exists());
    let listed = std::process::Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&listed.stdout).contains("orphan"));
    assert!(!paths.chat_dir(t.id("gone")).exists());
    let left: Vec<String> =
        t.d.store
            .list_jobs()
            .await
            .unwrap()
            .into_iter()
            .map(|j| j.name)
            .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    let clean = t.d.action(t.id("clean"), UserAction::Get).await.unwrap();
    assert!(clean.worktree_removed_at.is_some());
    // Job data stays on removal, and branches on removal and deletion.
    assert!(clean_log.exists());
    git(&repo, &["rev-parse", "--verify", "refs/heads/clean"]);
    git(&repo, &["rev-parse", "--verify", "refs/heads/done"]);
    let events = t.d.store.events(t.id("clean"), 100).await.unwrap();
    assert!(events.iter().any(|e| e.kind == "worktree-removed"));

    // The report carries the last run; a new run may start now.
    let r = t.d.storage_report().await.unwrap();
    assert!(r.cleanup.unwrap().finished_at.is_some());
    let v = serde_json::to_value(&run).unwrap();
    assert_eq!(v["items"][3]["state"], "failed");
    assert_eq!(v["items"][3]["kind"], "delete");
    assert!(v["startedAt"].is_number());
}
