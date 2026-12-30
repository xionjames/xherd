//! The real `xherd` binary: hook/report contract and an end-to-end run of the
//! daemon with a private tmux server.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_xherd");

fn xherd(home: &Path, cwd: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", home)
        .env("XHERD_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn queue_lines(home: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(home.join("hook-queue.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn hook_is_silent_and_queues_when_daemon_is_down() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    let down = format!("http://127.0.0.1:{}", free_port());

    // Not under xherd: nothing happens, exit 0, no output.
    let o = xherd(home.path(), wt.path(), &["hook", "stop"], &[], "{}");
    assert!(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty());
    // Garbage arguments still exit 0.
    let o = xherd(home.path(), wt.path(), &["hook"], &[], "");
    assert!(o.status.success() && o.stdout.is_empty());

    std::fs::create_dir(wt.path().join(".xherd")).unwrap();
    std::fs::write(
        wt.path().join(".xherd/agent.json"),
        r#"{"id":"A1","name":"SC-1"}"#,
    )
    .unwrap();
    let sub = wt.path().join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();
    let env = [("XHERD_URL", down.as_str()), ("XHERD_AGENT_TOKEN", "xh_x")];
    let o = xherd(
        home.path(),
        &sub,
        &["hook", "user-prompt-submit"],
        &env,
        r#"{"prompt":"hi","session_id":"s1"}"#,
    );
    assert!(o.status.success() && o.stdout.is_empty(), "{o:?}");
    let o = xherd(home.path(), &sub, &["hook", "stop"], &env, "not json");
    assert!(o.status.success() && o.stdout.is_empty());

    let q = queue_lines(home.path());
    assert_eq!(q.len(), 2);
    assert_eq!(q[0]["jobId"], "A1");
    assert_eq!(q[0]["event"], "user-prompt-submit");
    assert_eq!(q[0]["payload"]["session_id"], "s1");
    assert_eq!(q[1]["payload"]["raw"], "not json");
    assert!(
        q[1]["seq"].as_u64() > q[0]["seq"].as_u64(),
        "monotonic seq from .xherd/seq"
    );
}

#[test]
fn report_exit_codes() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    let o = xherd(
        home.path(),
        wt.path(),
        &["report", "--state", "idle"],
        &[],
        "",
    );
    assert_eq!(o.status.code(), Some(4));
    let o = xherd(
        home.path(),
        wt.path(),
        &["report", "--state", "sleepy"],
        &[],
        "",
    );
    assert_eq!(o.status.code(), Some(64));
    let o = xherd(
        home.path(),
        wt.path(),
        &["report"],
        &[("XHERD_AGENT_ID", "A1")],
        "",
    );
    assert_eq!(o.status.code(), Some(64));

    let down = format!("http://127.0.0.1:{}", free_port());
    let env = [("XHERD_AGENT_ID", "A1"), ("XHERD_URL", down.as_str())];
    let args = [
        "report",
        "--state",
        "blocked",
        "--message",
        "need a key",
        "--seq",
        "7",
    ];
    let o = xherd(home.path(), wt.path(), &args, &env, "");
    assert_eq!(o.status.code(), Some(0));
    let q = queue_lines(home.path());
    assert_eq!(
        (q[0]["event"].as_str(), q[0]["seq"].as_u64()),
        (Some("blocked"), Some(7))
    );
    assert_eq!(q[0]["payload"]["message"], "need a key");
}

struct Proc(Child, String);
impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = Command::new("tmux")
            .args(["-L", &self.1, "kill-server"])
            .output();
    }
}

#[test]
fn end_to_end_replay_and_live_hooks() {
    if Command::new("tmux").arg("-V").output().is_err() {
        eprintln!("tmux not installed; skipping");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    let port = free_port();
    let sock = format!("xherd-e2e-{}", std::process::id());
    std::fs::write(
        home.path().join("config.json"),
        serde_json::json!({"port": port, "tmuxSocket": sock}).to_string(),
    )
    .unwrap();

    // Seed a running agent with a live session and an agent token, as M1's `xherd new` will.
    let token = "xh_e2e_token";
    let id = {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let store = xherd_store::Store::open(
                &home.path().join("xherd.db"),
                &home.path().join("backups"),
            )
            .unwrap();
            let mut a = xherd_core::Job::new("SC-1", 1);
            a.status = xherd_core::Status::Running;
            store.put_job(&a).await.unwrap();
            store
                .insert_token(
                    "t1",
                    "agent",
                    Some(&a.id),
                    None,
                    &["hooks", "xap"],
                    &xherd_daemon::hash_token(token),
                    1,
                )
                .await
                .unwrap();
            a.id
        })
    };
    let ok = Command::new("tmux")
        .args([
            "-L",
            &sock,
            "new-session",
            "-d",
            "-s",
            "SC-1",
            "sleep",
            "600",
        ])
        .status()
        .unwrap();
    assert!(ok.success());

    // While the daemon is down, a stop is queued.
    let url = format!("http://127.0.0.1:{port}");
    let env = [
        ("XHERD_JOB_ID", id.as_str()),
        ("XHERD_URL", url.as_str()),
        ("XHERD_JOB_TOKEN", token),
    ];
    xherd(
        home.path(),
        wt.path(),
        &["hook", "stop"],
        &env,
        r#"{"message":"done"}"#,
    );
    assert_eq!(queue_lines(home.path()).len(), 1);

    let child = Command::new(BIN)
        .arg("daemon")
        .env("XHERD_HOME", home.path())
        .env("XHERD_LOG", "warn")
        // The container exports its own queue file; the test replays its own.
        .env_remove("XHERD_QUEUE")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Proc(child, sock.clone());
    let start = Instant::now();
    loop {
        let o = xherd(home.path(), wt.path(), &["status"], &[], "");
        if o.status.success() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "daemon did not come up"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let ls = || String::from_utf8(xherd(home.path(), wt.path(), &["ls"], &[], "").stdout).unwrap();
    assert!(
        ls().contains("idle"),
        "queued stop replayed on start: {}",
        ls()
    );
    assert!(!home.path().join("hook-queue.jsonl").exists());

    // Live hook: delivered directly, nothing queued, and fast.
    let t = Instant::now();
    let o = xherd(
        home.path(),
        wt.path(),
        &["hook", "user-prompt-submit"],
        &env,
        r#"{"prompt":"go","session_id":"sess-9"}"#,
    );
    let took = t.elapsed();
    assert!(o.status.success() && o.stdout.is_empty());
    assert!(!home.path().join("hook-queue.jsonl").exists());
    let out = ls();
    assert!(out.contains("running") && out.contains("sess-9"), "{out}");
    eprintln!("live hook round trip (process start included): {took:?}");

    // A wrong token is rejected, not queued.
    let bad = [
        ("XHERD_JOB_ID", id.as_str()),
        ("XHERD_URL", url.as_str()),
        ("XHERD_JOB_TOKEN", "nope"),
    ];
    xherd(home.path(), wt.path(), &["hook", "stop"], &bad, "{}");
    assert!(!home.path().join("hook-queue.jsonl").exists());

    // XAP: accepted (0), refused (2), refused with --json on stdout.
    let o = xherd(home.path(), wt.path(), &["ask", "which db?"], &env, "");
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(ls().contains("question: which db?"), "{}", ls());
    // The same question again changes nothing and says why.
    let o = xherd(home.path(), wt.path(), &["ask", "which db?"], &env, "");
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "ask: no change (this question is already asked)",
        "{o:?}"
    );
    let o = xherd(home.path(), wt.path(), &["approve", "SC-1"], &[], "");
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("answer it with"),
        "{o:?}"
    );
    let o = xherd(home.path(), wt.path(), &["task", "start", "T01"], &env, "");
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("no_flow"));
    let o = xherd(
        home.path(),
        wt.path(),
        &["--json", "stage", "enter", "spec"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(2));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(
        (v["ok"].as_bool(), v["code"].as_str()),
        (Some(false), Some("no_flow"))
    );

    // User actions through the CLI end the tmux session.
    let o = xherd(home.path(), wt.path(), &["pause", "SC-1"], &[], "");
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("paused"),
        "{o:?}"
    );
    let has = Command::new("tmux")
        .args(["-L", &sock, "has-session", "-t", "=SC-1"])
        .output()
        .unwrap();
    assert!(!has.status.success(), "session ended");
}

#[test]
fn xap_exit_codes_without_daemon() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    let down = format!("http://127.0.0.1:{}", free_port());

    // Not under xherd.
    let o = xherd(home.path(), wt.path(), &["gate", "open", "spec"], &[], "");
    assert_eq!(o.status.code(), Some(4));

    let env = [
        ("XHERD_JOB_ID", "A1"),
        ("XHERD_URL", down.as_str()),
        ("XHERD_JOB_TOKEN", "t"),
    ];
    // Needs an answer: unreachable.
    let o = xherd(home.path(), wt.path(), &["gate", "open", "spec"], &env, "");
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(queue_lines(home.path()).is_empty());
    // Report-only: queued.
    let o = xherd(
        home.path(),
        wt.path(),
        &["task", "done", "T01", "--evidence", "tests pass"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let q = queue_lines(home.path());
    assert_eq!(
        (q[0]["cmd"].as_str(), q[0]["args"]["id"].as_str()),
        (Some("task.done"), Some("T01"))
    );
    assert_eq!(q[0]["jobId"], "A1");
    // Usage errors.
    let o = xherd(home.path(), wt.path(), &["task", "done", "T01"], &env, "");
    assert_eq!(o.status.code(), Some(64));
    let o = xherd(
        home.path(),
        wt.path(),
        &["issue", "add", "--title", "x", "--severity", "huge"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(64));
}

/// R7: `xherd terminal-handler install|uninstall` renders the installer from
/// the saved config and runs it for this user, with no daemon running.
#[test]
fn terminal_handler_install_and_uninstall() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let bin = home.join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = home.join("tools.log");
    for t in ["xdg-mime", "update-desktop-database", "curl"] {
        let p = bin.join(t);
        std::fs::write(
            &p,
            format!("#!/bin/sh\necho \"{t} $*\" >> '{}'\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let workspace = home.join("ws");
    std::fs::write(
        home.join("config.json"),
        serde_json::json!({"port": 47999, "workspace": workspace}).to_string(),
    )
    .unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let env = [("PATH", path.as_str()), ("XHERD_TERM_OS", "linux")];
    let handler = home.join(".local/bin/xherd-open-terminal");
    let desktop = home.join(".local/share/applications/xherd-term.desktop");
    let conf = home.join(".config/xherd/terminal-handler.conf");

    let o = xherd(&home, &home, &["terminal-handler", "install"], &env, "");
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(handler.is_file() && desktop.is_file());
    let root = workspace.join("worktrees");
    let conf_text = std::fs::read_to_string(&conf).unwrap();
    assert!(
        conf_text.contains(&format!("root={}", root.display())),
        "{conf_text}"
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        calls.contains("xdg-mime default xherd-term.desktop"),
        "{calls}"
    );
    assert!(
        calls.contains("http://127.0.0.1:47999/api/v1/open-in/terminal-handler"),
        "{calls}"
    );

    let o = xherd(&home, &home, &["terminal-handler", "uninstall"], &env, "");
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!handler.exists() && !desktop.exists() && !conf.exists());

    // Inside the container it refuses: the handler belongs on the user's computer.
    let mut env = env.to_vec();
    env.push(("XHERD_SANDBOX", "1"));
    let o = xherd(&home, &home, &["terminal-handler", "install"], &env, "");
    assert_eq!(o.status.code(), Some(2));
    assert!(!handler.exists());
}

/// #141: a job's session has `XHERD_JOB_*` and `.xherd/job.json`; the old
/// names (the test above) still work for sessions started before.
#[test]
fn hook_reads_the_job_names() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    let down = format!("http://127.0.0.1:{}", free_port());
    std::fs::create_dir(wt.path().join(".xherd")).unwrap();
    std::fs::write(
        wt.path().join(".xherd/job.json"),
        r#"{"id":"J1","name":"sc-1"}"#,
    )
    .unwrap();
    let env = [("XHERD_URL", down.as_str()), ("XHERD_JOB_TOKEN", "xh_x")];
    let o = xherd(home.path(), wt.path(), &["hook", "stop"], &env, "{}");
    assert!(o.status.success() && o.stdout.is_empty(), "{o:?}");
    let q = queue_lines(home.path());
    assert_eq!(q.len(), 1);
    assert_eq!(q[0]["jobId"], "J1");
    // The environment's id wins over the file's.
    let env = [
        ("XHERD_URL", down.as_str()),
        ("XHERD_JOB_TOKEN", "xh_x"),
        ("XHERD_JOB_ID", "J2"),
    ];
    xherd(home.path(), wt.path(), &["hook", "stop"], &env, "{}");
    assert_eq!(queue_lines(home.path())[1]["jobId"], "J2");
}

/// A local git repository holding `files` (path, content), as a `file://` url.
fn plugin_repo(files: &[(&str, String)]) -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let p = repo.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    for args in [
        vec!["init", "--quiet", "-b", "main"],
        vec!["add", "--all"],
        vec!["commit", "--quiet", "-m", "x"],
    ] {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(&args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    let url = format!("file://{}", repo.path().display());
    (repo, url)
}

fn manifest(name: &str) -> String {
    serde_json::json!({"name": name, "kind": "host", "version": "1.0.0"}).to_string()
}

/// `xherd plugin …` against a daemon run in this process, which alone may
/// take `file://` sources (the binary never does).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_install_update_remove_and_ls() {
    let home = tempfile::tempdir().unwrap();
    let paths = xherd_core::paths::Paths::at(home.path());
    paths.ensure().unwrap();
    let ws = home.path().join("ws");
    xherd_core::config::Config {
        workspace: Some(ws.to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    let mut o = xherd_daemon::Options::new(
        std::sync::Arc::new(xherd_daemon::FakeDriver::default()),
        std::sync::Arc::new(xherd_daemon::SystemClock),
    );
    o.scheduler = None;
    o.allow_local_plugin_sources = true;
    let d = xherd_daemon::Daemon::start(paths, o).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(xherd_api::serve(d, listener, std::future::pending()));
    let cwd = tempfile::tempdir().unwrap();
    let env = [("XHERD_URL", url.as_str())];
    let run = |args: &[&str]| {
        let o = xherd(home.path(), cwd.path(), args, &env, "");
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };

    let (repo, src) = plugin_repo(&[("xherd-plugin.json", manifest("gitea"))]);

    // No terminal and no --yes: nothing is installed.
    let (code, _, err) = run(&["plugin", "install", &src]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("--yes"), "{err}");
    assert!(!run(&["plugin", "ls"]).1.contains("gitea"));

    // --yes installs, and `ls` shows where it came from.
    let (code, out, err) = run(&["plugin", "install", &src, "--yes"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("gitea 1.0.0") && out.contains("xherd daemon restart"),
        "{out}"
    );
    let sha = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "--short=7", "HEAD"])
            .current_dir(repo.path())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    // Not loaded yet: the running daemon says a restart is needed.
    let (_, ls, _) = run(&["plugin", "ls"]);
    assert!(
        ls.contains("Restart needed") && ls.contains("built-in"),
        "{ls}"
    );
    // A daemon started afterwards (as after a restart) lists it with its source.
    let mut o2 = xherd_daemon::Options::new(
        std::sync::Arc::new(xherd_daemon::FakeDriver::default()),
        std::sync::Arc::new(xherd_daemon::SystemClock),
    );
    o2.scheduler = None;
    let d2 = xherd_daemon::Daemon::start(xherd_core::paths::Paths::at(home.path()), o2)
        .await
        .unwrap();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url2 = format!("http://{}", l2.local_addr().unwrap());
    tokio::spawn(xherd_api::serve(d2, l2, std::future::pending()));
    let o = xherd(
        home.path(),
        cwd.path(),
        &["plugin", "ls"],
        &[("XHERD_URL", url2.as_str())],
        "",
    );
    let ls = String::from_utf8_lossy(&o.stdout);
    let line = ls.lines().find(|l| l.starts_with("gitea")).unwrap();
    assert!(line.ends_with(&format!("{src}@{}", sha.trim())), "{ls}");
    assert!(!ls.contains("Restart needed"), "{ls}");

    // Installing it again is refused.
    let (code, _, err) = run(&["plugin", "install", &src, "--yes"]);
    assert_eq!(code, Some(2));
    assert!(
        err.contains("plugin_exists") || err.contains("already"),
        "{err}"
    );

    // Update shows the manifest diff first.
    std::fs::write(
        repo.path().join("xherd-plugin.json"),
        serde_json::json!({"name": "gitea", "kind": "host", "version": "1.1.0"}).to_string(),
    )
    .unwrap();
    for args in [vec!["add", "--all"], vec!["commit", "--quiet", "-m", "v2"]] {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(&args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    let (code, _, err) = run(&["plugin", "update", "gitea"]);
    assert_eq!(code, Some(2), "{err}");
    let (code, out, err) = run(&["plugin", "update", "gitea", "--yes"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("-  \"version\": \"1.0.0\"") && out.contains("+  \"version\": \"1.1.0\""),
        "{out}"
    );
    assert!(out.contains("Updated gitea to 1.1.0"), "{out}");

    // Remove.
    let (code, _, _) = run(&["plugin", "remove", "gitea"]);
    assert_eq!(code, Some(2));
    let (code, out, err) = run(&["plugin", "remove", "gitea", "--forget", "--yes"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("Removed gitea with its settings and secrets"),
        "{out}"
    );
    // Installed and removed again: the loaded set is as it was at start.
    assert!(!run(&["plugin", "ls"]).1.contains("Restart needed"));
    let (code, _, err) = run(&["plugin", "remove", "github", "--yes"]);
    assert_eq!(code, Some(2), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_install_with_several_plugins_asks_for_a_path() {
    let home = tempfile::tempdir().unwrap();
    let paths = xherd_core::paths::Paths::at(home.path());
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(home.path().join("ws").to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    let mut o = xherd_daemon::Options::new(
        std::sync::Arc::new(xherd_daemon::FakeDriver::default()),
        std::sync::Arc::new(xherd_daemon::SystemClock),
    );
    o.scheduler = None;
    o.allow_local_plugin_sources = true;
    let d = xherd_daemon::Daemon::start(paths, o).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(xherd_api::serve(d, listener, std::future::pending()));
    let cwd = tempfile::tempdir().unwrap();
    let env = [("XHERD_URL", url.as_str())];
    let (_repo, src) = plugin_repo(&[
        ("plugins/a/xherd-plugin.json", manifest("alpha")),
        ("plugins/b/xherd-plugin.json", manifest("beta")),
    ]);
    let o = xherd(
        home.path(),
        cwd.path(),
        &["plugin", "install", &src, "--yes"],
        &env,
        "",
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(
        err.contains("--path") && err.contains("plugins/a") && err.contains("plugins/b"),
        "{err}"
    );
    let o = xherd(
        home.path(),
        cwd.path(),
        &["plugin", "install", &src, "--path", "plugins/b", "--yes"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stdout).contains("beta 1.0.0"));
}

/// One-shot HTTP server on a free port: answers the first request with
/// `status` and `body`, and returns the request (head and body) it got.
fn canned_server(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
    let (url, h) = canned_replies(&[(status, body)]);
    (url, std::thread::spawn(move || h.join().unwrap().remove(0)))
}

/// The same for several requests in a row, one reply each.
fn canned_replies(replies: &[(&str, &str)]) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let replies: Vec<String> = replies
        .iter()
        .map(|(status, body)| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        })
        .collect();
    let h = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in replies {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap_or(0);
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if rest.len() >= len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            s.write_all(reply.as_bytes()).unwrap();
            requests.push(String::from_utf8_lossy(&got).into_owned());
        }
        requests
    });
    (url, h)
}

const PERM_INPUT: &str = r#"{"session_id":"s1","tool_name":"Bash","tool_input":{"command":"rm -rf target"},"permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"rm:*"}],"behavior":"allow","destination":"localSettings"}]}"#;

#[test]
fn permission_request_prints_the_decision() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    std::fs::create_dir(wt.path().join(".xherd")).unwrap();
    std::fs::write(wt.path().join(".xherd/job.json"), r#"{"id":"J1"}"#).unwrap();
    let run = |status: &str, reply: &str, input: &str| {
        let (url, h) = canned_server(status, reply);
        let env = [("XHERD_URL", url.as_str()), ("XHERD_JOB_TOKEN", "xh_t")];
        let o = xherd(home.path(), wt.path(), &["permission-request"], &env, input);
        assert!(o.status.success() && o.stderr.is_empty(), "{o:?}");
        (String::from_utf8(o.stdout).unwrap(), h.join().unwrap())
    };
    let decision = |out: &str| -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(out).unwrap();
        assert_eq!(
            v["hookSpecificOutput"]["hookEventName"],
            "PermissionRequest"
        );
        v["hookSpecificOutput"]["decision"].clone()
    };

    let (out, req) = run("200 OK", r#"{"answer":"allow"}"#, PERM_INPUT);
    assert_eq!(decision(&out), serde_json::json!({"behavior": "allow"}));
    assert!(req.starts_with("POST /api/v1/hooks/permission "), "{req}");
    assert!(req.to_lowercase().contains("authorization: bearer xh_t"));
    let body: serde_json::Value =
        serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"jobId": "J1", "sessionId": "s1", "toolName": "Bash",
            "toolInput": {"command": "rm -rf target"}, "suggestions": true, "agentId": null})
    );
    // A sub-agent's request names it.
    let sub_agent = r#"{"session_id":"s1","tool_name":"Bash","tool_input":{},"agent_id":"a1"}"#;
    let (_, req) = run("200 OK", r#"{"answer":null}"#, sub_agent);
    let body: serde_json::Value =
        serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["agentId"], "a1");

    let (out, _) = run("200 OK", r#"{"answer":"allow-always"}"#, PERM_INPUT);
    let want: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(PERM_INPUT).unwrap()["permission_suggestions"]
            .clone();
    assert_eq!(
        decision(&out),
        serde_json::json!({"behavior": "allow", "updatedPermissions": want})
    );

    let (out, _) = run("200 OK", r#"{"answer":"deny"}"#, PERM_INPUT);
    assert_eq!(
        decision(&out),
        serde_json::json!({"behavior": "deny", "message": "Denied in xherd."})
    );

    // Nothing printed: no answer, an error status, a bad body, and
    // allow-always when the request had no suggestions to pass back.
    let plain = r#"{"session_id":"s1","tool_name":"Bash","tool_input":{}}"#;
    for (status, reply, input) in [
        ("200 OK", r#"{"answer":null}"#, PERM_INPUT),
        ("403 Forbidden", r#"{"error":"wrong_job"}"#, PERM_INPUT),
        ("200 OK", "not json", PERM_INPUT),
        ("200 OK", r#"{"answer":"allow-always"}"#, plain),
        ("200 OK", r#"{"answer":"maybe"}"#, PERM_INPUT),
    ] {
        let (out, _) = run(status, reply, input);
        assert!(out.is_empty(), "{status} {reply}: {out}");
    }
}

#[test]
fn permission_request_is_silent_without_token_or_daemon() {
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    // Not under xherd, or no token: nothing printed, exit 0.
    let o = xherd(
        home.path(),
        wt.path(),
        &["permission-request"],
        &[],
        PERM_INPUT,
    );
    assert!(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty());
    std::fs::create_dir(wt.path().join(".xherd")).unwrap();
    std::fs::write(wt.path().join(".xherd/job.json"), r#"{"id":"J1"}"#).unwrap();
    let o = xherd(
        home.path(),
        wt.path(),
        &["permission-request"],
        &[],
        PERM_INPUT,
    );
    assert!(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty());
    // Daemon unreachable, garbage input: nothing printed, nothing queued.
    let down = format!("http://127.0.0.1:{}", free_port());
    let env = [("XHERD_URL", down.as_str()), ("XHERD_JOB_TOKEN", "xh_t")];
    for input in [PERM_INPUT, "not json", ""] {
        let o = xherd(home.path(), wt.path(), &["permission-request"], &env, input);
        assert!(
            o.status.success() && o.stdout.is_empty() && o.stderr.is_empty(),
            "{o:?}"
        );
    }
    assert!(queue_lines(home.path()).is_empty());
}

#[test]
fn pair_prints_the_link_the_code_and_a_qr_code() {
    let home = tempfile::tempdir().unwrap();
    let reply = r#"{"code":"ABCDE23456","url":"https://box.example/#/pair/ABCDE23456","host":"box.example","expiresAt":600000,"qrSvg":"<svg/>"}"#;
    let (url, h) = canned_server("200 OK", reply);
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(
        home.path(),
        home.path(),
        &["pair", "--host", "box.example"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let out = String::from_utf8(o.stdout).unwrap();
    assert!(
        out.contains("https://box.example/#/pair/ABCDE23456"),
        "{out}"
    );
    assert!(out.contains("Code ABCDE23456 for box.example"), "{out}");
    assert!(out.lines().count() > 5, "a QR code of several rows: {out}");
    let req = h.join().unwrap();
    assert!(req.starts_with("POST /api/v1/devices/pair "), "{req}");
    let body: serde_json::Value =
        serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body, serde_json::json!({"host": "box.example"}));

    // A refusal is the daemon's message on stderr and exit 1.
    let (url, _) = canned_server("400 Bad Request", r#"{"error":"no trusted host set"}"#);
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(home.path(), home.path(), &["pair"], &env, "");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("no trusted host set"));
}

#[test]
fn user_token_rotate_asks_the_daemon_then_prints_the_new_token() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"userToken":"xh_new_token"}"#,
    )
    .unwrap();
    let (url, h) = canned_server("200 OK", r#"{"ok":true}"#);
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(
        home.path(),
        home.path(),
        &["user-token", "--rotate"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "xh_new_token");
    assert!(
        h.join()
            .unwrap()
            .starts_with("POST /api/v1/user-token/rotate ")
    );

    // The daemon refuses or is down: nothing is printed, the old token stays.
    let (url, _) = canned_server("500 Internal Server Error", r#"{"error":"boom"}"#);
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(
        home.path(),
        home.path(),
        &["user-token", "--rotate"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(o.stdout.is_empty());
}

#[test]
fn provider_test_and_models_print_the_answer_and_exit_by_status() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str], status: &str, reply: &str| {
        let (url, h) = canned_server(status, reply);
        let env = [("XHERD_URL", url.as_str())];
        let o = xherd(home.path(), home.path(), args, &env, "");
        let request = h.join().unwrap();
        (
            o.status.code(),
            String::from_utf8(o.stdout).unwrap(),
            String::from_utf8(o.stderr).unwrap(),
            request,
        )
    };

    let test = ["provider", "test", "work"];
    let (code, out, _, request) = run(
        &test,
        "200 OK",
        r#"{"status":"ok","message":"the connection works"}"#,
    );
    assert_eq!(
        (code, out.as_str()),
        (Some(0), "work: the connection works\n")
    );
    assert!(request.starts_with("POST /api/v1/providers/work/test "));
    let (code, ..) = run(&test, "200 OK", r#"{"status":"unsupported","message":"m"}"#);
    assert_eq!(code, Some(0));
    let (code, out, ..) = run(
        &test,
        "200 OK",
        r#"{"status":"key-refused","httpStatus":401,"message":"refused"}"#,
    );
    assert_eq!((code, out.as_str()), (Some(1), "work: refused\n"));
    let (code, out, err, _) = run(&test, "404 Not Found", r#"{"error":"no such"}"#);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("no such"), "{err}");

    let (code, out, err, request) = run(
        &["provider", "models", "work", "--runtime", "opencode"],
        "200 OK",
        r#"{"status":"ok","models":["a/b","c"],"dropped":2,"message":"m"}"#,
    );
    assert_eq!((code, out.as_str()), (Some(0), "a/b\nc\n"));
    assert_eq!(err, "2 ids left out\n");
    assert!(request.starts_with("GET /api/v1/providers/work/models?runtime=opencode "));
    let reply = r#"{"status":"unreachable","models":[],"dropped":0,"message":"gone"}"#;
    let (code, out, err, _) = run(&["provider", "models", "work"], "200 OK", reply);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (Some(1), "", "work: gone\n")
    );
    let (code, out, ..) = run(&["--json", "provider", "models", "work"], "200 OK", reply);
    assert_eq!(code, Some(1));
    let printed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(printed["message"], "gone");
}

#[test]
fn doctor_prints_checks_and_connections_and_exits_by_what_fails() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str], replies: &[(&str, &str)]| {
        let (url, h) = canned_replies(replies);
        let env = [("XHERD_URL", url.as_str())];
        let o = xherd(home.path(), home.path(), args, &env, "");
        let requests = h.join().unwrap();
        (
            o.status.code(),
            String::from_utf8(o.stdout).unwrap(),
            requests,
        )
    };
    let checks = r#"{"checks":[
        {"id":"tmux","group":"system","label":"tmux","required":true,"ok":true,"detail":"3.5"},
        {"id":"gh","group":"hosts","label":"gh","required":false,"ok":false,"detail":"missing"}]}"#;
    let used =
        r#"{"providers":[{"name":"work","usedBy":["agent:coder"]},{"name":"spare","usedBy":[]}]}"#;
    let ok = r#"{"status":"ok","message":"the connection works"}"#;
    let refused = r#"{"status":"key-refused","message":"refused"}"#;

    // An optional check and an unused connection that fail do not fail it.
    let (code, out, requests) = run(
        &["doctor"],
        &[
            ("200 OK", checks),
            ("200 OK", used),
            ("200 OK", ok),
            ("200 OK", refused),
        ],
    );
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(
        out,
        "ok   tmux: 3.5\n\
         WARN gh: missing\n\
         ok   connection work (used by agent:coder): the connection works\n\
         WARN connection spare (not used): refused\n"
    );
    assert!(requests[0].starts_with("GET /api/v1/checks "));
    assert!(requests[1].starts_with("GET /api/v1/providers "));
    assert!(requests[2].starts_with("POST /api/v1/providers/work/test "));

    // A connection in use whose test is refused fails it.
    let one = r#"{"providers":[{"name":"work","usedBy":["default"]}]}"#;
    let none = r#"{"checks":[]}"#;
    let (code, out, _) = run(
        &["doctor"],
        &[
            ("200 OK", none),
            ("200 OK", one),
            ("422 Unprocessable Entity", r#"{"error":"no apiKey"}"#),
        ],
    );
    assert_eq!(
        (code, out.as_str()),
        (
            Some(1),
            "FAIL connection work (used by default): no apiKey\n"
        )
    );

    // So do a required check and a `providers` check.
    for (group, required) in [("system", true), ("providers", false)] {
        let bad = format!(
            r#"{{"checks":[{{"group":"{group}","label":"x","required":{required},"ok":false,"detail":"d"}}]}}"#
        );
        let (code, out, _) = run(
            &["--json", "doctor"],
            &[("200 OK", &bad), ("200 OK", r#"{"providers":[]}"#)],
        );
        assert_eq!(code, Some(1), "{group}");
        let printed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(printed["checks"][0]["group"], group);
    }

    // No daemon.
    let env = [("XHERD_URL", "http://127.0.0.1:1")];
    let o = xherd(home.path(), home.path(), &["doctor"], &env, "");
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn commit_changes_lists_and_commits_the_users_edits() {
    let home = tempfile::tempdir().unwrap();
    let run =
        |url: &str, args: &[&str]| xherd(home.path(), home.path(), args, &[("XHERD_URL", url)], "");
    let set = r#"{"job":"feat","merging":false,"files":[{"path":"a b.svg","status":"modified","new":true},{"path":"c.md","status":"added","new":false}]}"#;
    let done =
        r#"{"job":{"commits":[{"id":"U01","sha":"0123456789ab","files":["a b.svg","c.md"]}]}}"#;
    let body = |req: &str| -> serde_json::Value {
        serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap()
    };

    let (url, h) = canned_server("200 OK", set);
    let o = run(&url, &["commit-changes", "feat", "--list"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("modified   a b.svg (new)"), "{out}");
    assert!(out.contains("added      c.md\n"), "{out}");
    assert!(
        h.join()
            .unwrap()
            .starts_with("GET /api/v1/jobs/feat/changes ")
    );

    // Without --files the whole set is read, then committed.
    let (url, h) = canned_replies(&[("200 OK", set), ("200 OK", done)]);
    let o = run(&url, &["commit-changes", "feat", "-m", "Update art"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("committed U01 0123456 (2 files)"), "{out}");
    let req = h.join().unwrap();
    assert!(req[1].starts_with("POST /api/v1/jobs/feat/commit-changes "));
    assert_eq!(
        body(&req[1]),
        serde_json::json!({"files": ["a b.svg", "c.md"], "subject": "Update art", "accept": false})
    );

    // A conflicted file is left out of "all", and said so.
    let mixed = r#"{"job":"feat","files":[{"path":"c.md","status":"added"},{"path":"x.md","status":"conflicted"}]}"#;
    let (url, h) = canned_replies(&[("200 OK", mixed), ("200 OK", done)]);
    let o = run(&url, &["commit-changes", "feat", "-m", "x"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("skipped, it has conflicts: x.md"));
    assert_eq!(
        body(&h.join().unwrap()[1])["files"],
        serde_json::json!(["c.md"])
    );

    // Chosen files go as given; a warning says how to accept it.
    let (url, h) = canned_server(
        "409 Conflict",
        r#"{"error":"possible secret","code":"needs_accept"}"#,
    );
    let o = run(
        &url,
        &["commit-changes", "feat", "--files", "c.md,d", "-m", "x"],
    );
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .contains("possible secret (pass --accept to commit anyway)")
    );
    assert_eq!(
        body(&h.join().unwrap())["files"],
        serde_json::json!(["c.md", "d"])
    );

    let (url, _) = canned_server("200 OK", r#"{"job":"feat","files":[]}"#);
    let o = run(&url, &["commit-changes", "feat", "-m", "x"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("no changes to commit"));

    // A message is required unless only listing.
    let o = run("http://127.0.0.1:9", &["commit-changes", "feat"]);
    assert_eq!(o.status.code(), Some(64), "{o:?}");
}

#[test]
fn copy_files_copies_untracked_files_and_reports() {
    let home = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("repo");
    let worktree = dir.path().join("wt");
    std::fs::create_dir(&source).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&source)
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "job",
        worktree.to_str().unwrap(),
    ]);
    std::fs::write(source.join(".env"), "A=1\n").unwrap();

    let request = serde_json::json!({
        "source": source, "worktree": worktree, "entries": [".env", "missing"],
    });
    let o = xherd(
        home.path(),
        dir.path(),
        &["copy-files"],
        &[],
        &request.to_string(),
    );
    assert!(o.status.success(), "{o:?}");
    let out: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(out["files"], serde_json::json!([".env"]));
    assert!(out["warnings"][0].as_str().unwrap().contains("missing"));
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "A=1\n"
    );

    // A request it cannot carry out: exit 1, the reason on stderr only.
    let o = xherd(home.path(), dir.path(), &["copy-files"], &[], "{}");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).contains("source is missing"));
}

/// `xherd show <args>` against canned replies: exit code, stdout, stderr and
/// the requests made.
fn show(args: &[&str], replies: &[(&str, &str)]) -> (Option<i32>, String, String, Vec<String>) {
    let home = tempfile::tempdir().unwrap();
    let (url, h) = canned_replies(replies);
    let argv: Vec<&str> = std::iter::once("show")
        .chain(args.iter().copied())
        .collect();
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(home.path(), home.path(), &argv, &env, "");
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.code() != Some(64), "{err}");
    let requests = h.join().unwrap();
    (o.status.code(), out, err, requests)
}

/// The answer of `GET /jobs/{id}`: a feature job with `fields` over it.
fn job_reply(fields: serde_json::Value, events: serde_json::Value) -> String {
    let mut job = serde_json::json!({"name": "demo", "status": "waiting-input", "flow": "feature",
        "stage": "spec", "statusSince": 5});
    for (k, v) in fields.as_object().unwrap() {
        job[k] = v.clone();
    }
    serde_json::json!({"job": job, "events": events}).to_string()
}

fn docs_job() -> String {
    job_reply(
        serde_json::json!({"gate": {"kind": "docs", "stage": "spec", "role": "spec",
            "files": [{"path": "spec.md", "sha256": "aa"}, {"path": "my notes.md", "sha256": "bb"}],
            "needsHuman": "it touches auth", "questions": ["Which store?"],
            "asked": ["Keep the old flag?"]}}),
        serde_json::json!([]),
    )
}

#[test]
fn show_docs_gate_prints_documents_without_control_characters() {
    let job = docs_job();
    let doc = serde_json::json!({"path": "spec.md", "sha256": "aa",
            "text": "# Title\r\n\tindented \u{1b}[2J\u{7}\u{9b}\u{202e}end"})
    .to_string();
    let notes = serde_json::json!({"path": "my notes.md", "sha256": "bb", "text": "Notes"});
    let (code, out, err, requests) = show(
        &["demo"],
        &[
            ("200 OK", &job),
            ("200 OK", &doc),
            ("200 OK", &notes.to_string()),
        ],
    );
    assert_eq!(code, Some(0), "{err}");
    for want in [
        "demo",
        "waiting-input",
        "feature",
        "spec",
        "it touches auth",
        "Which store?",
        "Keep the old flag?",
        "# Title\n",
        "\tindented \\u{1b}[2J\\u{7}\\u{9b}\\u{202e}end",
        "Notes",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(
        !out.chars()
            .any(|c| (c.is_control() && c != '\n' && c != '\t') || c == '\u{202e}'),
        "{out:?}"
    );
    assert!(requests[0].starts_with("GET /api/v1/jobs/demo "));
    assert!(requests[1].starts_with("GET /api/v1/jobs/demo/file?path=spec.md "));
    assert!(requests[2].starts_with("GET /api/v1/jobs/demo/file?path=my%20notes.md "));
}

fn permission_job(options: &[&str]) -> String {
    job_reply(
        serde_json::json!({"status": "blocked", "blockReason": "permission",
            "waiting": [{"id": "p1", "kind": "permission", "since": 1, "tool": "Bash",
                "summary": "cargo build", "options": options, "answerable": true}]}),
        serde_json::json!([]),
    )
}

#[test]
fn show_permission_card_prints_the_whole_input() {
    let job = permission_job(&["allow", "allow-always", "deny"]);
    let long = "x".repeat(200);
    let input = serde_json::json!({"id": "p1", "tool": "Bash", "input": {
        "command": format!("cargo build\n\u{1b}]0;t\u{7}echo {long}"), "timeout": 5}})
    .to_string();
    let (code, out, err, requests) = show(&["demo"], &[("200 OK", &job), ("200 OK", &input)]);
    assert_eq!(code, Some(0), "{err}");
    assert!(requests[1].starts_with("GET /api/v1/jobs/demo/permissions/p1 "));
    for want in [
        "permission p1 (Bash)",
        "  cargo build\n",
        &format!("  \\u{{1b}}]0;t\\u{{7}}echo {long}\n"),
        "  timeout: 5\n",
        // At the margin, where the indented input cannot put a line.
        "\nxherd allow demo p1\n",
        "\nxherd allow demo p1 --always\n",
        "\nxherd deny demo p1\n",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(!out.contains('\u{1b}'), "{out:?}");

    // Not offered: no `--always`. Another tool: its input as indented JSON.
    let job = permission_job(&["allow", "deny"]);
    let input = serde_json::json!({"id": "p1", "tool": "Write",
        "input": {"file_path": "a.rs", "content": "a\u{202e}b"}})
    .to_string();
    let (_, out, _, _) = show(&["demo"], &[("200 OK", &job), ("200 OK", &input)]);
    assert!(!out.contains("--always"), "{out}");
    assert!(out.contains("\"file_path\": \"a.rs\""), "{out}");
    assert!(out.contains("a\\u{202e}b"), "{out}");
}

#[test]
fn show_says_when_the_input_is_unavailable() {
    let job = permission_job(&["allow", "deny"]);
    // An older daemon has no such route.
    let (code, out, err, _) = show(
        &["demo"],
        &[("200 OK", &job), ("405 Method Not Allowed", "")],
    );
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("cargo build"), "{out}");
    assert!(out.contains("full input is unavailable"), "{out}");
}

#[test]
fn show_prints_the_command_for_each_gate() {
    let cases = [
        (
            serde_json::json!({"gate": {"kind": "commit", "id": "C01", "subject": "Add it",
                "message": "Add it\n\nlong story", "files": ["a.rs", "b.rs"],
                "needsHuman": "big diff"}}),
            vec![
                "C01",
                "Add it",
                "long story",
                "a.rs",
                "b.rs",
                "big diff",
                "xherd diff demo",
            ],
        ),
        (
            serde_json::json!({"gate": {"kind": "question", "text": "Which one?"}}),
            vec!["Which one?", "xherd send demo"],
        ),
        (
            serde_json::json!({"lastMessage": "Shall I go on?"}),
            vec!["Shall I go on?", "xherd send demo"],
        ),
        (
            serde_json::json!({"gate": {"kind": "flow-pick", "pack": "xherd", "flow": "bugfix",
                "reason": "it is broken"}}),
            vec!["it is broken", "xherd pick-flow demo bugfix"],
        ),
        (
            serde_json::json!({"gate": {"kind": "pr-triage", "count": 3}}),
            vec!["3 ", "web UI"],
        ),
        (
            serde_json::json!({"gate": {"kind": "pr-replies", "count": 2}}),
            vec!["2 ", "web UI"],
        ),
    ];
    for (fields, wants) in cases {
        let job = job_reply(fields, serde_json::json!([]));
        let (code, out, err, _) = show(&["demo"], &[("200 OK", &job)]);
        assert_eq!(code, Some(0), "{err}");
        for want in wants {
            assert!(out.contains(want), "{want}: {out}");
        }
    }
}

#[test]
fn show_question_card_and_failure() {
    let job = job_reply(
        serde_json::json!({"mcpWarning": "no MCP here", "waiting": [{"id": "q1",
            "kind": "question", "since": 1, "summary": "Pick", "answerable": true,
            "questions": [{"question": "Which db?", "header": "DB", "multiSelect": false,
                "options": [{"label": "sqlite", "description": "one file"}]}]}]}),
        serde_json::json!([]),
    );
    let (_, out, _, requests) = show(&["demo"], &[("200 OK", &job)]);
    assert_eq!(requests.len(), 1);
    for want in [
        "question q1",
        "Which db?",
        "sqlite",
        "one file",
        "web UI or the terminal",
        "no MCP here",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }

    let job = job_reply(
        serde_json::json!({"status": "error", "setup": {"state": "failed", "step": "pnpm i",
            "index": 1, "total": 2, "output": "ENOENT"}}),
        // Newest first.
        serde_json::json!([
            {"kind": "setup-failed", "payload": {"step": "pnpm i", "why": "exit 1"}},
            {"kind": "start-failed", "payload": {"error": "an older failure"}},
        ]),
    );
    let (_, out, _, _) = show(&["demo"], &[("200 OK", &job)]);
    for want in ["exit 1", "pnpm i", "step 1 of 2", "ENOENT"] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(!out.contains("an older failure"), "{out}");

    // A session lost later is the reason, not what failed before it.
    let job = job_reply(
        serde_json::json!({"status": "error"}),
        serde_json::json!([
            {"kind": "session-lost", "payload": null},
            {"kind": "start-failed", "payload": {"error": "an older failure"}},
        ]),
    );
    let (_, out, _, _) = show(&["demo"], &[("200 OK", &job)]);
    assert!(out.contains("the session was lost"), "{out}");
    assert!(!out.contains("an older failure"), "{out}");
}

#[test]
fn show_json_and_refusal() {
    let job = permission_job(&["allow", "deny"]);
    let input = r#"{"id":"p1","tool":"Bash","input":{"command":"ls"}}"#;
    let (code, out, err, _) = show(&["demo", "--json"], &[("200 OK", &job), ("200 OK", input)]);
    assert_eq!(code, Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["job"]["name"], "demo");
    assert_eq!(v["job"]["statusSince"], 5);
    assert_eq!(v["job"]["blockReason"], "permission");
    assert!(v["gate"].is_null());
    assert!(v["job"]["lastMessage"].is_null());
    assert_eq!(v["documents"], serde_json::json!([]));
    assert_eq!(v["cards"][0]["id"], "p1");
    assert_eq!(v["cards"][0]["input"]["command"], "ls");

    let job = docs_job();
    let doc = r#"{"path":"spec.md","sha256":"aa","text":"A","dataUrl":null}"#;
    let (_, out, _, _) = show(
        &["demo", "--json"],
        &[("200 OK", &job), ("200 OK", doc), ("200 OK", doc)],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["gate"]["kind"], "docs");
    assert_eq!(
        v["documents"][0],
        serde_json::json!({"path": "spec.md", "sha256": "aa", "text": "A"})
    );

    let job = job_reply(
        serde_json::json!({"status": "waiting-input", "lastMessage": "Shall I go on?"}),
        serde_json::json!([]),
    );
    let (_, out, _, _) = show(&["demo", "--json"], &[("200 OK", &job)]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["job"]["lastMessage"], "Shall I go on?");

    let (code, out, err, _) = show(
        &["nope"],
        &[(
            "404 Not Found",
            r#"{"error":"no job nope","code":"not_found"}"#,
        )],
    );
    assert_eq!(code, Some(2), "{out}");
    assert!(err.contains("no job nope"), "{err}");
}

#[test]
fn answer_is_refused_inside_a_job_before_any_request() {
    let home = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    for (var, value) in [("XHERD_ENV", "1"), ("XHERD_JOB_TOKEN", "t")] {
        for argv in [
            &["approve", "demo"][..],
            &["changes", "demo", "redo it"],
            &["allow", "demo", "p1"],
            &["deny", "demo"],
            &["job", "allow", "demo", "p1", "--always"],
        ] {
            let env = [("XHERD_URL", url.as_str()), (var, value)];
            let o = xherd(home.path(), home.path(), argv, &env, "");
            let err = String::from_utf8_lossy(&o.stderr).into_owned();
            assert_eq!(o.status.code(), Some(2), "{var} {argv:?}: {err}");
            assert!(err.contains("only the user"), "{var} {argv:?}: {err}");
            assert!(listener.accept().is_err(), "{var} {argv:?}: a request");
        }
    }
}

/// A daemon with one running job `SC-1`, served over HTTP.
struct Answering {
    home: tempfile::TempDir,
    d: xherd_daemon::Daemon,
    url: String,
    job: xherd_core::Job,
}

impl Answering {
    async fn start() -> Answering {
        use xherd_core::report::{Report, ReportEvent};
        let home = tempfile::tempdir().unwrap();
        let paths = xherd_core::paths::Paths::at(home.path());
        paths.ensure().unwrap();
        let ws = home.path().join("ws");
        xherd_core::config::Config {
            workspace: Some(ws.to_string_lossy().into_owned()),
            ..Default::default()
        }
        .save(&paths.config())
        .unwrap();
        let mut o = xherd_daemon::Options::new(
            std::sync::Arc::new(xherd_daemon::FakeDriver::default()),
            std::sync::Arc::new(xherd_daemon::SystemClock),
        );
        o.scheduler = None;
        // The chat card is logged only for a session with a transcript folder.
        let projects = home.path().join("projects");
        std::fs::create_dir_all(projects.join("p")).unwrap();
        let runtime = o
            .builtin_plugins
            .iter_mut()
            .find(|m| m.name == "claude-code")
            .unwrap();
        runtime.data["terminal"]["resume"]["transcripts"] = projects.to_string_lossy().into();
        let d = xherd_daemon::Daemon::start(paths, o).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(xherd_api::serve(
            d.clone(),
            listener,
            std::future::pending(),
        ));
        let mut job = xherd_core::Job::new("SC-1", 1);
        job.workdir = Some("/tmp".into());
        job.launch = Some(vec!["fake-runtime".into()]);
        let job = d.create_job(job).await.unwrap();
        let a = Answering { home, d, url, job };
        a.until(|j| j.status == xherd_core::Status::Running).await;
        a.d.report(Report {
            id: "r1".into(),
            job_id: a.job.id.clone(),
            event: ReportEvent::SessionStart,
            payload: serde_json::json!({"session_id": "s1"}),
            seq: 1,
            at: 0,
        })
        .await;
        // There is no scheduler: this tick starts following the session's chat.
        a.d.sup.tick(xherd_daemon::TickKind::ScreenScan);
        a
    }

    async fn until(&self, done: impl Fn(&xherd_core::Job) -> bool) -> xherd_core::Job {
        for _ in 0..400 {
            let j = self.d.action("SC-1", xherd_daemon::UserAction::Get).await;
            let j = j.unwrap();
            if done(&j) {
                return j;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the job never got there");
    }

    /// A permission request for `command`, and the id of its card.
    async fn ask(
        &self,
        command: &str,
        suggestions: bool,
    ) -> (
        tokio::task::JoinHandle<Option<xherd_core::chat::PermOption>>,
        String,
    ) {
        let before = self.until(|_| true).await.waiting.len();
        let (sup, id) = (self.d.sup.clone(), self.job.id.clone());
        let input = serde_json::json!({"command": command});
        let hook = tokio::spawn(async move {
            sup.permission(
                &id,
                xherd_daemon::actor::PermRequest {
                    tool: "Bash".into(),
                    input,
                    suggestions,
                    agent_id: None,
                },
            )
            .await
        });
        let j = self.until(|j| j.waiting.len() > before).await;
        (hook, j.waiting.last().unwrap().id.clone())
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let env = [("XHERD_URL", self.url.as_str())];
        let o = xherd(self.home.path(), self.home.path(), args, &env, "");
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answer_allow_reaches_the_hook_and_is_recorded_as_from_the_cli() {
    use xherd_core::chat::{AnsweredFrom, ChatBody, PermOption, Resolution};
    let a = Answering::start().await;

    let (hook, id) = a.ask("rm -rf \u{1b}[2J", false).await;
    let (code, out, err) = a.run(&["allow", "SC-1", &id, "--always"]);
    assert_eq!(code, Some(2), "{out}");
    assert!(err.contains("not offered"), "{err}");

    let (code, out, err) = a.run(&["allow", "SC-1", &id]);
    assert_eq!(code, Some(0), "{err}");
    for want in [id.as_str(), "Bash", "rm -rf \\u{1b}[2J", "allowed"] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(!out.contains('\u{1b}'), "{out:?}");
    assert_eq!(hook.await.unwrap(), Some(PermOption::Allow));
    let answered = xherd_daemon::chat::ChatLog::new(&a.d.paths, &a.job.id)
        .replay(0)
        .into_iter()
        .any(|e| {
            matches!(
                e.body,
                ChatBody::Permission {
                    state: Resolution::Answered {
                        from: AnsweredFrom::Cli,
                        ..
                    },
                    ..
                }
            )
        });
    assert!(
        answered,
        "{:?}",
        xherd_daemon::chat::ChatLog::new(&a.d.paths, &a.job.id).replay(0)
    );
    // The Activity tab shows the event's payload.
    let events = a.d.store.events(&a.job.id, 50).await.unwrap();
    let event = events.iter().find(|e| e.kind == "user.permission").unwrap();
    assert_eq!(event.payload.as_ref().unwrap()["from"], "cli", "{event:?}");

    let (code, out, err) = a.run(&["allow", "SC-1", &id]);
    assert_eq!(code, Some(2), "{out}");
    assert!(err.contains("not waiting"), "{err}");

    let (hook, id) = a.ask("ls", true).await;
    let (code, out, err) = a.run(&["allow", "SC-1", &id, "--always"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("always"), "{out}");
    assert_eq!(hook.await.unwrap(), Some(PermOption::AllowAlways));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answer_deny_picks_the_only_request_and_lists_several() {
    use xherd_core::chat::PermOption;
    let a = Answering::start().await;

    let (code, out, err) = a.run(&["deny", "SC-1"]);
    assert_eq!(code, Some(2), "{out}");
    assert!(err.contains("no permission request"), "{err}");

    let (first, one) = a.ask("cargo build", false).await;
    let (second, two) = a.ask("cargo test", false).await;
    let (code, out, err) = a.run(&["deny", "SC-1"]);
    assert_eq!(code, Some(2), "{out}");
    for want in [one.as_str(), two.as_str(), "cargo build", "cargo test"] {
        assert!(err.contains(want), "{want}: {err}");
    }

    let (code, out, err) = a.run(&["deny", "SC-1", &one]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("denied") && out.contains("cargo build"),
        "{out}"
    );
    assert_eq!(first.await.unwrap(), Some(PermOption::Deny));

    let (code, out, err) = a.run(&["deny", "SC-1"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains(&two) && out.contains("cargo test"), "{out}");
    assert_eq!(second.await.unwrap(), Some(PermOption::Deny));
}

/// Runs `args` against a canned daemon; the exit code, stdout and request lines.
fn listing(args: &[&str], replies: &[(&str, &str)]) -> (Option<i32>, String, Vec<String>) {
    let home = tempfile::tempdir().unwrap();
    let (url, h) = canned_replies(replies);
    let env = [("XHERD_URL", url.as_str())];
    let o = xherd(home.path(), home.path(), args, &env, "");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.code() != Some(64), "{err}");
    let requests = h
        .join()
        .unwrap()
        .iter()
        .map(|r| r.lines().next().unwrap_or("").to_string())
        .collect();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    (o.status.code(), out, requests)
}

fn inbox_replies() -> (String, String) {
    let job = |name: &str, fields: serde_json::Value| {
        let mut j = serde_json::json!({"name": name, "status": "waiting-input", "statusSince": 50});
        for (k, v) in fields.as_object().unwrap() {
            j[k] = v.clone();
        }
        j
    };
    let commit =
        serde_json::json!({"kind": "commit", "id": "C02", "subject": "Add it", "files": ["a.rs"]});
    let jobs = serde_json::json!({"jobs": [
        job("asks", serde_json::json!({"statusSince": 40, "lastMessage": "Which \u{1b}[2J one?"})),
        job("card", serde_json::json!({"status": "running", "statusSince": 1, "waiting": [
            {"id": "p1", "kind": "permission", "since": 10, "summary": "Bash: rm x"}]})),
        job("gated", serde_json::json!({"status": "paused", "statusSince": 30, "gate": commit})),
        job("stuck", serde_json::json!({"status": "blocked", "statusSince": 60,
            "blockReason": "no API key"})),
        job("busy", serde_json::json!({"status": "running", "gate": commit})),
        job("auto", serde_json::json!({"status": "paused", "gate": commit,
            "autoApprovePending": true})),
        job("over", serde_json::json!({"status": "done", "gate": commit})),
    ]});
    let todo = |id: &str, status: &str, due: u64| serde_json::json!({"id": id, "title": format!("title {id}"), "status": status, "due": due});
    let mut failed = todo("t2", "error", 55);
    failed["lastCheck"] = serde_json::json!({"at": 1, "outcome": "error", "summary": "no network"});
    let todos = serde_json::json!({"todos": [
        failed, todo("t1", "due", 20), todo("t3", "scheduled", 1), todo("t4", "done", 1),
    ]});
    (jobs.to_string(), todos.to_string())
}

#[test]
fn inbox_lists_only_what_waits_oldest_first() {
    let (jobs, todos) = inbox_replies();
    let (code, out, requests) = listing(&["inbox"], &[("200 OK", &jobs), ("200 OK", &todos)]);
    assert_eq!(code, Some(0));
    assert!(requests[0].starts_with("GET /api/v1/jobs "), "{requests:?}");
    assert!(
        requests[1].starts_with("GET /api/v1/todos "),
        "{requests:?}"
    );
    assert_eq!(
        out,
        "job card (running): Bash: rm x\n\
         todo t1 (due): title t1\n\
         job gated (paused): commit C02: a.rs\n\
         job asks (waiting-input): Which \\u{1b}[2J one?\n\
         todo t2 (error): title t2: no network\n\
         job stuck (blocked): no API key\n"
    );
}

#[test]
fn inbox_json_and_empty() {
    let (jobs, todos) = inbox_replies();
    let replies = [("200 OK", jobs.as_str()), ("200 OK", todos.as_str())];
    let (code, out, _) = listing(&["inbox", "--json"], &replies);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["items"][0],
        serde_json::json!({"kind": "job", "name": "card", "title": "card",
            "status": "running", "since": 10, "text": "Bash: rm x"})
    );
    assert_eq!(
        v["items"][1],
        serde_json::json!({"kind": "todo", "id": "t1", "title": "title t1",
            "status": "due", "since": 20, "text": ""})
    );
    assert_eq!(v["items"].as_array().unwrap().len(), 6);

    let empty = [("200 OK", r#"{"jobs":[]}"#), ("200 OK", r#"{"todos":[]}"#)];
    let (code, out, _) = listing(&["inbox"], &empty);
    assert_eq!((code, out.as_str()), (Some(0), "nothing needs you\n"));

    let (code, _, _) = listing(&["inbox"], &[("500 Oops", r#"{"error":"boom"}"#)]);
    assert_eq!(code, Some(2));
}

#[test]
fn inbox_ls_json_prints_the_jobs() {
    let (jobs, _) = inbox_replies();
    let (code, out, _) = listing(&["ls", "--json"], &[("200 OK", &jobs)]);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v, serde_json::from_str::<serde_json::Value>(&jobs).unwrap());
}

#[test]
fn wait_returns_when_the_job_needs_you() {
    let running = job_reply(
        serde_json::json!({"status": "running"}),
        serde_json::json!([]),
    );
    let asks = job_reply(
        serde_json::json!({"lastMessage": "Which \u{1b}[2J\none?"}),
        serde_json::json!([]),
    );
    // A 5xx answer (a restarting daemon) is ridden out.
    let replies = [
        ("200 OK", running.as_str()),
        ("502 Bad Gateway", "{}"),
        ("200 OK", asks.as_str()),
    ];
    let (code, out, requests) = listing(&["wait", "demo"], &replies);
    assert_eq!(code, Some(0));
    assert_eq!(out, "job demo (waiting-input): Which \\u{1b}[2J one?\n");
    assert!(
        requests[0].starts_with("GET /api/v1/jobs/demo "),
        "{requests:?}"
    );

    let (code, out, _) = listing(&["wait", "demo", "--json"], &[("200 OK", &asks)]);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"job": "demo", "status": "waiting-input", "result": "needs-you",
            "text": "Which \u{1b}[2J\none?"})
    );
}

#[test]
fn wait_exit_codes_for_ended_timeout_and_refused() {
    // Ended is checked before needs-you: a paused job that kept a gate is ended.
    for status in ["done", "cancelled", "error", "paused"] {
        let gate = serde_json::json!({"kind": "commit", "id": "C02", "files": []});
        let reply = job_reply(
            serde_json::json!({"status": status, "gate": gate}),
            serde_json::json!([]),
        );
        let (code, out, _) = listing(&["wait", "demo"], &[("200 OK", &reply)]);
        assert_eq!(code, Some(5), "{status}");
        assert_eq!(out, format!("job demo ({status}): ended\n"));
    }

    let running = job_reply(
        serde_json::json!({"status": "running"}),
        serde_json::json!([]),
    );
    let (code, out, _) = listing(
        &["wait", "demo", "--timeout", "0", "--json"],
        &[("200 OK", &running)],
    );
    assert_eq!(code, Some(4));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["result"], "timeout");
    assert_eq!(v["status"], "running");

    // Too long to count: no deadline, not a panic.
    let waiting = job_reply(
        serde_json::json!({"status": "waiting-input"}),
        serde_json::json!([]),
    );
    let max = u64::MAX.to_string();
    let (code, out, _) = listing(
        &["wait", "demo", "--timeout", &max],
        &[("200 OK", &waiting)],
    );
    assert_eq!(code, Some(0), "{out}");

    let (code, out, _) = listing(
        &["wait", "nope"],
        &[("404 Not Found", r#"{"error":"no such job"}"#)],
    );
    assert_eq!((code, out.as_str()), (Some(2), ""));
}

/// An answer that cannot be read is never "nothing to do".
#[test]
fn inbox_show_and_wait_refuse_an_unreadable_answer() {
    let jobs = ("200 OK", r#"{"jobs":["#);
    let todos = ("200 OK", r#"{"todos":[]}"#);
    let (code, out, _) = listing(&["inbox"], &[jobs, todos]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    let replies = [("200 OK", r#"{"jobs":[]}"#), ("200 OK", "{}")];
    let (code, out, _) = listing(&["inbox"], &replies);
    assert_eq!((code, out.as_str()), (Some(2), ""));

    let (code, out, _) = listing(&["show", "demo"], &[("200 OK", "{")]);
    assert_eq!((code, out.as_str()), (Some(2), ""));

    // wait asks again, as for a restarting daemon.
    let asks = job_reply(
        serde_json::json!({"lastMessage": "Which one?"}),
        serde_json::json!([]),
    );
    let replies = [("200 OK", "{"), ("200 OK", asks.as_str())];
    let (code, out, _) = listing(&["wait", "demo"], &replies);
    assert_eq!(code, Some(0));
    assert_eq!(out, "job demo (waiting-input): Which one?\n");
}

#[test]
fn wait_always_says_why() {
    for (status, why) in [
        ("waiting-input", "waiting for input"),
        ("blocked", "blocked"),
    ] {
        let reply = job_reply(serde_json::json!({"status": status}), serde_json::json!([]));
        let (code, out, _) = listing(&["wait", "demo"], &[("200 OK", &reply)]);
        assert_eq!(code, Some(0));
        assert_eq!(out, format!("job demo ({status}): {why}\n"));
    }
}

/// Takes the real 30 seconds a daemon may stay unreachable.
#[test]
fn wait_gives_up_on_an_unreachable_daemon() {
    let home = tempfile::tempdir().unwrap();
    let url = format!("http://127.0.0.1:{}", free_port());
    let env = [("XHERD_URL", url.as_str())];
    let began = std::time::Instant::now();
    let o = xherd(
        home.path(),
        home.path(),
        &["wait", "demo", "--json"],
        &env,
        "",
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(began.elapsed() >= Duration::from_secs(30));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["result"], "unreachable");
}

#[test]
fn agent_tier_is_sent_listed_and_checked() {
    let home = tempfile::tempdir().unwrap();
    let (url, h) = canned_replies(&[
        ("200 OK", r#"{"name":"dev","version":1,"status":"idle"}"#),
        ("200 OK", r#"{"agents":[{"name":"dev","tier":"low"}]}"#),
    ]);
    let env = [("XHERD_URL", url.as_str())];
    let run = |args: &[&str]| xherd(home.path(), home.path(), args, &env, "");
    assert!(
        run(&["agent", "new", "dev", "--tier", "low"])
            .status
            .success()
    );
    let ls = run(&["agent", "ls"]);
    let out = String::from_utf8_lossy(&ls.stdout);
    assert!(out.contains("TIER") && out.contains(" low "), "{out}");
    let requests = h.join().unwrap();
    let body = requests[0].split_once("\r\n\r\n").unwrap().1;
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["tier"], "low");

    let bad = run(&["agent", "new", "dev", "--tier", "huge"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("possible values"));
}
