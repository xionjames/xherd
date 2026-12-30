//! Supervisor and actor tests with a fake driver and a manual clock.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use xherd_core::paths::Paths;
use xherd_core::report::{Report, ReportEvent};
use xherd_core::{Job, Status, queue};
use xherd_daemon::*;

struct T {
    _dir: tempfile::TempDir,
    d: Daemon,
    drv: Arc<FakeDriver>,
    clock: Arc<ManualClock>,
}

async fn daemon_with(dir: tempfile::TempDir, max: usize, tweak: impl FnOnce(&mut Options)) -> T {
    let paths = Paths::at(dir.path());
    let cfg = xherd_core::config::Config {
        max_concurrent_jobs: max,
        ..Default::default()
    };
    paths.ensure().unwrap();
    cfg.save(&paths.config()).unwrap();
    let drv = Arc::new(FakeDriver::default());
    let clock = Arc::new(ManualClock::new(1_000_000));
    let mut o = Options::new(drv.clone(), clock.clone());
    tweak(&mut o);
    let d = Daemon::start(paths, o).await.unwrap();
    T {
        _dir: dir,
        d,
        drv,
        clock,
    }
}

async fn daemon(max: usize) -> T {
    daemon_with(tempfile::tempdir().unwrap(), max, |_| {}).await
}

fn agent(name: &str, created: i64) -> Job {
    let mut a = Job::new(name, created);
    a.workdir = Some("/tmp".into());
    a.launch = Some(vec!["fake-runtime".into(), "--go".into()]);
    a
}

fn rep(a: &Job, id: &str, event: ReportEvent, seq: u64, payload: Value) -> Report {
    Report {
        id: id.into(),
        job_id: a.id.clone(),
        event,
        payload,
        seq,
        at: 0,
    }
}

async fn status(d: &Daemon, who: &str) -> Status {
    d.action(who, UserAction::Get).await.unwrap().status
}

async fn wait_status(d: &Daemon, who: &str, want: Status) {
    for _ in 0..200 {
        if status(d, who).await == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{who} never reached {want}; is {}", status(d, who).await);
}

#[tokio::test]
async fn slots_queue_and_start_order() {
    let t = daemon(1).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    let b = t.d.create_job(agent("SC-2", 2)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    assert_eq!(status(&t.d, "SC-2").await, Status::Queued);
    assert!(
        t.d.create_job(agent("SC-1", 3)).await.is_err(),
        "names are unique"
    );

    let started = t.drv.calls();
    assert_eq!(started, vec!["start SC-1 fake-runtime --go"]);
    // The agent token was minted and only its hash is stored.
    let events = t.d.store.events(&a.id, 10).await.unwrap();
    assert!(events.iter().any(|e| e.kind == "session-started"));

    t.d.action("SC-1", UserAction::Pause).await.unwrap();
    wait_status(&t.d, "SC-2", Status::Running).await;
    assert_eq!(status(&t.d, &a.id).await, Status::Paused);
    assert!(t.drv.calls().contains(&"stop SC-1".to_string()));

    // Resume puts SC-1 back in the queue; it waits for SC-2's slot.
    t.d.action("SC-1", UserAction::Resume).await.unwrap();
    assert_eq!(status(&t.d, "SC-1").await, Status::Queued);
    t.d.action(
        &b.id,
        UserAction::Cancel {
            remove_worktree: false,
        },
    )
    .await
    .unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
}

#[tokio::test]
async fn pause_all_stops_everything_and_starts_nothing() {
    let t = daemon(1).await;
    t.d.create_job(agent("SC-1", 1)).await.unwrap();
    t.d.create_job(agent("SC-2", 2)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    assert_eq!(status(&t.d, "SC-2").await, Status::Queued);

    let mut paused = t.d.pause_all().await.unwrap();
    paused.sort();
    assert_eq!(paused, ["SC-1", "SC-2"]);
    assert_eq!(status(&t.d, "SC-1").await, Status::Paused);
    assert_eq!(status(&t.d, "SC-2").await, Status::Paused);
    // The slot SC-1 freed did not start SC-2, and nothing was asked of the agent.
    assert_eq!(
        t.drv.calls(),
        vec!["start SC-1 fake-runtime --go", "stop SC-1"]
    );
    assert!(t.d.pause_all().await.unwrap().is_empty());
}

#[tokio::test]
async fn failed_start_is_an_error_and_frees_the_slot() {
    let t = daemon(1).await;
    t.drv.fail_start.store(true, Ordering::SeqCst);
    t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Error).await;
    t.drv.fail_start.store(false, Ordering::SeqCst);
    let mut no_launch = agent("SC-2", 2);
    no_launch.launch = None;
    t.d.create_job(no_launch).await.unwrap();
    wait_status(&t.d, "SC-2", Status::Error).await;
    t.d.create_job(agent("SC-3", 3)).await.unwrap();
    wait_status(&t.d, "SC-3", Status::Running).await;
}

#[tokio::test]
async fn first_prompt_is_typed_once_the_session_is_ready() {
    let t = daemon(4).await;
    let mut a = agent("SC-1", 1);
    a.pack = Some("xherd".into());
    a.flow = Some("feature".into());
    a.next_prompt = Some("/xherd:feature SC-1 add login".into());
    let a = t.d.create_job(a).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    assert_eq!(t.drv.calls(), vec!["start SC-1 fake-runtime --go"]);

    let start = rep(&a, "s1", ReportEvent::SessionStart, 1, Value::Null);
    assert_eq!(t.d.report(start).await, Some(ReportResult::Applied));
    let typed = r#"send SC-1 "/xherd:feature SC-1 add login" 1"#.to_string();
    assert_eq!(t.drv.calls().last(), Some(&typed));
    // Not acknowledged yet: Claude Code may start a second session and lose
    // the typed text, so the command is typed again at the next start.
    let now = t.d.action("SC-1", UserAction::Get).await.unwrap();
    assert!(now.next_prompt.is_some());
    let again = rep(&a, "s2", ReportEvent::SessionStart, 2, Value::Null);
    t.d.report(again).await;
    assert_eq!(t.drv.calls().iter().filter(|c| **c == typed).count(), 2);

    // Once a prompt is submitted the command is done; a later session start
    // (e.g. after /clear) types nothing.
    let submit = rep(&a, "p1", ReportEvent::UserPromptSubmit, 3, Value::Null);
    t.d.report(submit).await;
    let now = t.d.action("SC-1", UserAction::Get).await.unwrap();
    assert_eq!(now.next_prompt, None);
    let clear = rep(&a, "s3", ReportEvent::SessionStart, 4, Value::Null);
    t.d.report(clear).await;
    assert_eq!(t.drv.calls().iter().filter(|c| **c == typed).count(), 2);
}

#[tokio::test]
async fn reports_sequence_dedupe_and_unknown_agents() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;

    let stop = rep(&a, "r2", ReportEvent::Stop, 2, json!({"message": "done"}));
    assert_eq!(t.d.report(stop.clone()).await, Some(ReportResult::Applied));
    assert_eq!(status(&t.d, "SC-1").await, Status::Idle);
    assert_eq!(t.d.report(stop).await, Some(ReportResult::Duplicate));
    let old = rep(&a, "r1", ReportEvent::Working, 1, Value::Null);
    assert_eq!(t.d.report(old).await, Some(ReportResult::Stale));
    assert_eq!(status(&t.d, "SC-1").await, Status::Idle);

    let ghost = Job::new("NOPE-1", 0);
    assert_eq!(
        t.d.report(rep(&ghost, "x", ReportEvent::Stop, 1, Value::Null))
            .await,
        None
    );

    // Permission prompts come mid-turn: working first, then the notification.
    let working = rep(&a, "r3", ReportEvent::Working, 3, Value::Null);
    assert_eq!(t.d.report(working).await, Some(ReportResult::Applied));
    let mut notes = t.d.hub.subscribe();
    let blocked = rep(
        &a,
        "r4",
        ReportEvent::Notification,
        4,
        json!({"message": "Allow Bash?"}),
    );
    assert_eq!(t.d.report(blocked).await, Some(ReportResult::Applied));
    let mut saw_notify = false;
    while let Ok(c) = notes.try_recv() {
        saw_notify |= matches!(c, Change::Notify { ref text, .. } if text.contains("Allow Bash?"));
    }
    assert!(saw_notify);

    // R-021: never type into a blocked agent.
    let err =
        t.d.action("SC-1", UserAction::Send { text: "hi".into() })
            .await
            .unwrap_err();
    assert_eq!(err.code, "agent_blocked");

    // Persisted, and reloaded the same after a restart of the actor's view.
    let stored = t.d.store.get_job(&a.id).await.unwrap().unwrap();
    assert_eq!(stored.last_seq, 4);
    assert_eq!(stored.status, Status::Blocked);
}

#[tokio::test]
async fn reports_after_pause_do_not_revive() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    t.d.action("SC-1", UserAction::Pause).await.unwrap();
    let r = rep(&a, "late", ReportEvent::SessionStart, 9, Value::Null);
    assert_eq!(t.d.report(r).await, Some(ReportResult::Dormant));
    assert_eq!(status(&t.d, "SC-1").await, Status::Paused);
}

#[tokio::test]
async fn reconcile_marks_lost_sessions() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    t.d.reconcile().await;
    assert_eq!(status(&t.d, "SC-1").await, Status::Running);
    let starts = |t: &T| {
        t.drv
            .calls()
            .iter()
            .filter(|c| c.starts_with("start "))
            .count()
    };
    // A vanished session is resumed by itself twice per hour...
    for n in 2..=3 {
        t.drv.alive.lock().unwrap().clear();
        t.d.reconcile().await;
        for _ in 0..50 {
            if starts(&t) == n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(starts(&t), n);
        assert_ne!(status(&t.d, "SC-1").await, Status::Error);
    }
    // ...then it stays in error until the user presses Resume.
    t.drv.alive.lock().unwrap().clear();
    t.d.reconcile().await;
    wait_status(&t.d, "SC-1", Status::Error).await;
    let ev = t.d.store.events(&a.id, 50).await.unwrap();
    assert!(ev.iter().any(|e| e.kind == "session-lost"));
    assert_eq!(ev.iter().filter(|e| e.kind == "auto-resume").count(), 2);
    t.d.action("SC-1", UserAction::Resume).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
}

#[tokio::test]
async fn a_restart_resumes_a_running_agent_instead_of_failing_it() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    // The container restarted: the session is gone.
    t.drv.alive.lock().unwrap().clear();
    t.d.reconcile_with(true).await;
    // Queued again and started in a new session, not left in error.
    for _ in 0..50 {
        if t.drv
            .calls()
            .iter()
            .filter(|c| c.starts_with("start "))
            .count()
            == 2
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        t.drv
            .calls()
            .iter()
            .filter(|c| c.starts_with("start "))
            .count(),
        2
    );
    assert_ne!(status(&t.d, "SC-1").await, Status::Error);
    let ev = t.d.store.events(&a.id, 20).await.unwrap();
    assert!(ev.iter().any(|e| e.kind == "session-lost"));
}

#[tokio::test]
async fn idle_alert_once_and_parking() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    let b = t.d.create_job(agent("SC-2", 2)).await.unwrap();
    wait_status(&t.d, "SC-2", Status::Running).await;
    t.d.report(rep(
        &a,
        "a1",
        ReportEvent::Stop,
        1,
        json!({"message": "ok"}),
    ))
    .await;
    t.d.report(rep(
        &b,
        "b1",
        ReportEvent::Stop,
        1,
        json!({"message": "Which port?"}),
    ))
    .await;
    assert_eq!(status(&t.d, "SC-2").await, Status::WaitingInput);

    t.clock.advance(14 * 60_000);
    t.d.sup.tick(TickKind::IdleCheck);
    t.d.sup.tick(TickKind::ParkCheck);
    assert!(
        !t.d.action("SC-1", UserAction::Get)
            .await
            .unwrap()
            .idle_alerted
    );

    t.clock.advance(20 * 60_000);
    t.d.sup.tick(TickKind::IdleCheck);
    t.d.sup.tick(TickKind::IdleCheck);
    t.d.sup.tick(TickKind::ParkCheck);
    assert!(
        t.d.action("SC-1", UserAction::Get)
            .await
            .unwrap()
            .idle_alerted
    );
    let alerts =
        t.d.store
            .events(&a.id, 50)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "idle-alert")
            .count();
    assert_eq!(alerts, 1);
    wait_status(&t.d, "SC-2", Status::Parked).await;
    assert!(t.drv.calls().contains(&"stop SC-2".to_string()));
}

/// R12: a user message that starts like the pack's commands for the job's
/// runtime gets that runtime's Enter count; other text gets one.
#[tokio::test]
async fn a_sent_slash_command_uses_the_runtimes_enter_count() {
    let t = daemon(4).await;
    let mut a = agent("SC-1", 1);
    a.pack = Some("xherd".into());
    a.runtime = Some("opencode".into());
    let a = t.d.create_job(a).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    t.d.report(rep(&a, "s1", ReportEvent::Stop, 1, Value::Null))
        .await;
    for text in ["/xherd/next", "plain words"] {
        t.d.action("SC-1", UserAction::Send { text: text.into() })
            .await
            .unwrap();
        t.d.report(rep(&a, text, ReportEvent::Stop, 10, Value::Null))
            .await;
    }
    let sends: Vec<String> = t
        .drv
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("send"))
        .collect();
    assert_eq!(
        sends,
        vec![
            r#"send SC-1 "/xherd/next" 2"#,
            r#"send SC-1 "plain words" 1"#
        ]
    );
}

#[tokio::test]
async fn delivery_is_retried_once_when_not_acknowledged() {
    let dir = tempfile::tempdir().unwrap();
    let t = daemon_with(dir, 4, |o| o.delivery_ack = Duration::from_millis(250)).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    t.d.report(rep(&a, "a1", ReportEvent::Stop, 1, Value::Null))
        .await;

    t.d.action(
        "SC-1",
        UserAction::Send {
            text: "go on".into(),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let sends: Vec<String> = t
        .drv
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("send"))
        .collect();
    assert_eq!(sends, vec!["send SC-1 \"go on\" 1", "send SC-1 \"\" 1"]);

    // An acknowledged delivery is not retried.
    t.d.action(
        "SC-1",
        UserAction::Send {
            text: "again".into(),
        },
    )
    .await
    .unwrap();
    t.d.report(rep(
        &a,
        "a2",
        ReportEvent::UserPromptSubmit,
        2,
        json!({"prompt": "again"}),
    ))
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let sends = t
        .drv
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("send"))
        .count();
    assert_eq!(sends, 3);
}

#[tokio::test]
async fn screen_rules_block_and_unblock() {
    let dir = tempfile::tempdir().unwrap();
    let rules = xherd_term::ScreenRules::new(&["Do you want to proceed\\?"], 5).unwrap();
    let t = daemon_with(dir, 4, |o| o.screen_rules = Some(rules)).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;

    *t.drv.screen.lock().unwrap() = "Bash(rm -rf build)\nDo you want to proceed?\n1. Yes".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "SC-1", Status::Blocked).await;

    *t.drv.screen.lock().unwrap() = "working…".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "SC-1", Status::Running).await;

    // A real report still applies after daemon reports (separate sequences).
    let r = rep(&a, "r1", ReportEvent::Stop, 1, Value::Null);
    assert_eq!(t.d.report(r).await, Some(ReportResult::Applied));
}

/// #280 T06: a limit banner on a running job's screen pauses it with a timed
/// retry, whatever `limitFallback` says (the switch is T08); the notice has no
/// banner text and a paused job is not handled again.
#[tokio::test]
async fn limit_banner_pauses_with_a_timed_retry() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("LM-1", 1)).await.unwrap();
    wait_status(&t.d, "LM-1", Status::Running).await;
    let mut rx = t.d.hub.subscribe();

    // Normal output that mentions limits is not a banner.
    *t.drv.screen.lock().unwrap() = "● Added a rate limit reached check to src/rl.rs".into();
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_status(&t.d, "LM-1", Status::Running).await;

    let now = t.clock.now();
    *t.drv.screen.lock().unwrap() = "✻ Working…\n5-hour limit reached ∙ resets 3pm".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "LM-1", Status::Paused).await;
    let shown = t.d.action("LM-1", UserAction::Get).await.unwrap();
    let w = shown.limit_wait.expect("a wait is recorded");
    assert_eq!(w.runtime, "claude-code");
    assert!(w.reset_from_banner);
    assert!(w.retry_at > now);
    assert!(shown.limit_move.is_none());

    let kinds: Vec<String> =
        t.d.store
            .events(&a.id, 50)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
    assert!(kinds.iter().any(|k| k == "limit-reached"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "limit-waiting"), "{kinds:?}");
    let mut notes = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { kind, text, .. } = c {
            notes.push((kind, text));
        }
    }
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, "limit");
    assert!(!notes[0].1.contains("5-hour"), "{notes:?}");

    // The banner is still on a screen: the paused job is not handled twice.
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let again = t.d.action("LM-1", UserAction::Get).await.unwrap();
    assert_eq!(again.limit_wait, Some(w));
}

/// Without a reset time on the screen the wait is `limitRetryMinutes` (R6).
#[tokio::test]
async fn limit_banner_without_a_time_waits_the_configured_minutes() {
    let t = daemon(4).await;
    t.d.create_job(agent("LM-2", 1)).await.unwrap();
    wait_status(&t.d, "LM-2", Status::Running).await;
    let now = t.clock.now();
    *t.drv.screen.lock().unwrap() = "Claude usage limit reached.".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "LM-2", Status::Paused).await;
    let w =
        t.d.action("LM-2", UserAction::Get)
            .await
            .unwrap()
            .limit_wait;
    let w = w.expect("a wait is recorded");
    assert!(!w.reset_from_banner);
    assert_eq!(w.retry_at, now + 30 * 60_000);
}

fn starts(t: &T) -> usize {
    t.drv
        .calls()
        .iter()
        .filter(|c| c.starts_with("start "))
        .count()
}

async fn pause_on_limit(t: &T, name: &str, banner: &str) {
    *t.drv.screen.lock().unwrap() = banner.into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, name, Status::Paused).await;
}

/// #280 T07: at the retry time the daemon resumes the job in a fresh session
/// and clears the wait; before it, the job stays paused.
#[tokio::test]
async fn limit_retry_resumes_at_the_retry_time() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("LR-1", 1)).await.unwrap();
    wait_status(&t.d, "LR-1", Status::Running).await;
    pause_on_limit(&t, "LR-1", "Claude usage limit reached.").await;
    let before = starts(&t);

    t.clock.advance(29 * 60_000);
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status(&t.d, "LR-1").await, Status::Paused);

    t.clock.advance(2 * 60_000);
    *t.drv.screen.lock().unwrap() = "working…".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "LR-1", Status::Running).await;
    assert_eq!(starts(&t), before + 1);
    let shown = t.d.action("LR-1", UserAction::Get).await.unwrap();
    assert!(shown.limit_wait.is_none());
    let kinds: Vec<String> =
        t.d.store
            .events(&a.id, 50)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
    assert!(kinds.iter().any(|k| k == "limit-retry"), "{kinds:?}");
}

/// A limit that shows again after a retry waits at least `limitRetryMinutes`,
/// even when the banner names a nearer time (R6).
#[tokio::test]
async fn limit_retry_second_limit_waits_the_interval() {
    let t = daemon(4).await;
    t.d.create_job(agent("LR-2", 1)).await.unwrap();
    wait_status(&t.d, "LR-2", Status::Running).await;
    pause_on_limit(&t, "LR-2", "Claude usage limit reached.").await;
    t.clock.advance(31 * 60_000);
    *t.drv.screen.lock().unwrap() = "working…".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "LR-2", Status::Running).await;

    // Whatever time the banner names, the wait is at least the interval.
    let now = t.clock.now();
    pause_on_limit(&t, "LR-2", "5-hour limit reached ∙ resets 3pm").await;
    let w =
        t.d.action("LR-2", UserAction::Get)
            .await
            .unwrap()
            .limit_wait
            .unwrap();
    assert!(w.retry_at >= now + 30 * 60_000, "{w:?}");
}

/// A manual Resume clears the wait; Cancel wait leaves the job paused with no
/// retry.
#[tokio::test]
async fn limit_retry_manual_resume_and_cancel_wait() {
    let t = daemon(4).await;
    t.d.create_job(agent("LR-3", 1)).await.unwrap();
    wait_status(&t.d, "LR-3", Status::Running).await;
    pause_on_limit(&t, "LR-3", "Claude usage limit reached.").await;
    t.d.action("LR-3", UserAction::Resume).await.unwrap();
    wait_status(&t.d, "LR-3", Status::Running).await;
    assert!(
        t.d.action("LR-3", UserAction::Get)
            .await
            .unwrap()
            .limit_wait
            .is_none()
    );

    *t.drv.screen.lock().unwrap() = "working…".into();
    pause_on_limit(&t, "LR-3", "Claude usage limit reached.").await;
    t.d.action("LR-3", UserAction::CancelLimitWait)
        .await
        .unwrap();
    let before = starts(&t);
    t.clock.advance(60 * 60_000);
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status(&t.d, "LR-3").await, Status::Paused);
    assert_eq!(starts(&t), before);
    assert!(
        t.d.action("LR-3", UserAction::Get)
            .await
            .unwrap()
            .limit_wait
            .is_none()
    );
    // Nothing to cancel any more.
    assert!(
        t.d.action("LR-3", UserAction::CancelLimitWait)
            .await
            .is_err()
    );
}

/// A wait does not outlive the pause: a cancelled job shows no wait, and a
/// job running again with a stale wait scans for a limit once more (review F01).
#[tokio::test]
async fn limit_wait_is_dropped_when_the_job_leaves_the_pause() {
    let t = daemon(4).await;
    t.d.create_job(agent("LR-9", 1)).await.unwrap();
    wait_status(&t.d, "LR-9", Status::Running).await;
    pause_on_limit(&t, "LR-9", "Claude usage limit reached.").await;
    t.d.action("LR-9", UserAction::MarkDone).await.unwrap();
    assert_eq!(status(&t.d, "LR-9").await, Status::Done);
    assert!(
        t.d.action("LR-9", UserAction::Get)
            .await
            .unwrap()
            .limit_wait
            .is_none()
    );
}

/// The wait is stored with the job: a restarted daemon still retries it.
#[tokio::test]
async fn limit_retry_survives_a_restart() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("LR-4", 1)).await.unwrap();
    wait_status(&t.d, "LR-4", Status::Running).await;
    pause_on_limit(&t, "LR-4", "Claude usage limit reached.").await;

    let clock = Arc::new(ManualClock::new(t.clock.now() + 31 * 60_000));
    let o = Options::new(t.drv.clone(), clock);
    let d = Daemon::start(t.d.paths.clone(), o).await.unwrap();
    assert_eq!(status(&d, &a.id).await, Status::Paused);
    *t.drv.screen.lock().unwrap() = "working…".into();
    d.sup.tick(TickKind::ScreenScan);
    wait_status(&d, &a.id, Status::Running).await;
    assert!(
        d.action(&a.id, UserAction::Get)
            .await
            .unwrap()
            .limit_wait
            .is_none()
    );
}

/// A daemon with `limitFallback` set for claude-code (`on`).
async fn limit_daemon(on: bool) -> T {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    let mut cfg = xherd_core::config::Config {
        max_concurrent_jobs: 4,
        ..Default::default()
    };
    cfg.limit_fallback.insert("claude-code".into(), on);
    paths.ensure().unwrap();
    cfg.save(&paths.config()).unwrap();
    let drv = Arc::new(FakeDriver::default());
    let clock = Arc::new(ManualClock::new(1_000_000));
    let o = Options::new(drv.clone(), clock.clone());
    let d = Daemon::start(paths, o).await.unwrap();
    T {
        _dir: dir,
        d,
        drv,
        clock,
    }
}

/// A job on claude-code whose agent falls back to `fallback`, in a git
/// worktree of its own (the switch writes the new runtime's hook file there).
fn switch_job(name: &str, fallback: &str, models: Value, repo: &std::path::Path) -> Job {
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    let mut a = agent(name, 1);
    a.workdir = Some(repo.to_string_lossy().into_owned());
    a.runtime = Some("claude-code".into());
    let snap: xherd_core::agent_def::JobAgent = serde_json::from_value(json!({
        "id": "a1", "name": "a1", "version": 1, "runtime": "claude-code",
        "fallbackRuntime": fallback, "models": models,
    }))
    .unwrap();
    a.set_agent(snap);
    a
}

fn start_calls(t: &T) -> Vec<String> {
    t.drv
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("start "))
        .collect()
}

/// #280 T08: a limit on a runtime with `limitFallback` on moves the job to the
/// agent's fallback runtime in a fresh session: the runtime, the launch (with
/// `models[to]`), the hook file and `limitMove` change; one notice, no banner.
#[tokio::test]
async fn limit_switch_launches_the_fallback() {
    let t = limit_daemon(true).await;
    let repo = tempfile::tempdir().unwrap();
    let a =
        t.d.create_job(switch_job(
            "LS-1",
            "opencode",
            json!({"opencode": "anthropic/test-model"}),
            repo.path(),
        ))
        .await
        .unwrap();
    wait_status(&t.d, "LS-1", Status::Running).await;
    assert_eq!(start_calls(&t).len(), 1);
    let mut rx = t.d.hub.subscribe();

    *t.drv.screen.lock().unwrap() = "✻ Working…\n5-hour limit reached ∙ resets 3pm".into();
    t.d.sup.tick(TickKind::ScreenScan);
    for _ in 0..200 {
        if start_calls(&t).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let calls = start_calls(&t);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[1].contains("opencode"), "{calls:?}");
    assert!(
        calls[1].contains("--model anthropic/test-model"),
        "{calls:?}"
    );
    wait_status(&t.d, "LS-1", Status::Running).await;

    let shown = t.d.action("LS-1", UserAction::Get).await.unwrap();
    assert_eq!(shown.runtime.as_deref(), Some("opencode"));
    assert_eq!(shown.agent().unwrap().runtime, "opencode");
    assert_eq!(shown.model.as_deref(), Some("anthropic/test-model"));
    let m = shown.limit_move.expect("the move is recorded");
    assert_eq!(
        (m.from.as_str(), m.to.as_str()),
        ("claude-code", "opencode")
    );
    assert!(shown.limit_wait.is_none());
    assert!(
        repo.path().join(".opencode/plugin/xherd.js").exists(),
        "the fallback's hook file is written"
    );

    let kinds: Vec<String> =
        t.d.store
            .events(&a.id, 50)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
    assert!(kinds.iter().any(|k| k == "limit-reached"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "limit-switched"), "{kinds:?}");
    let mut notes = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { kind, text, .. } = c {
            notes.push((kind, text));
        }
    }
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!notes[0].1.contains("5-hour"), "{notes:?}");
}

/// R7: the move resolves every agent again, so the agent of a later stage
/// starts on the new runtime with its tier's model there, and the model asked
/// for on the old runtime is forgotten.
#[tokio::test]
async fn limit_switch_resolves_every_agent_for_the_new_runtime() {
    let t = limit_daemon(true).await;
    let repo = tempfile::tempdir().unwrap();
    let mut job = switch_job("LS-6", "opencode", json!({}), repo.path());
    job.pack = Some("xherd".into());
    job.flow = Some("feature".into());
    job.stage = Some("spec".into());
    job.model = Some("opus".into());
    job.requested_model = Some("opus".into());
    let later: xherd_core::agent_def::JobAgent = serde_json::from_value(json!({
        "id": "a2", "name": "a2", "version": 1, "runtime": "claude-code",
        "tier": "low", "model": "haiku", "launch": ["claude", "--model", "haiku"],
    }))
    .unwrap();
    job.agents.insert("a2".into(), later);
    for (stage, agent) in [("spec", "a1"), ("design", "a2")] {
        job.stage_agents.insert(
            stage.into(),
            xherd_core::agent_def::StageAgent {
                agent: agent.into(),
                human: false,
            },
        );
    }
    let a = t.d.create_job(job).await.unwrap();
    wait_status(&t.d, "LS-6", Status::Running).await;

    *t.drv.screen.lock().unwrap() = "5-hour limit reached ∙ resets 3pm".into();
    t.d.sup.tick(TickKind::ScreenScan);
    for _ in 0..200 {
        if start_calls(&t).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_status(&t.d, "LS-6", Status::Running).await;
    *t.drv.screen.lock().unwrap() = String::new();
    let moved = t.d.action("LS-6", UserAction::Get).await.unwrap();
    assert_eq!(moved.requested_model, None);
    assert_eq!(moved.agents["a2"].runtime, "opencode");

    // The job reaches the next stage; its next session is that agent's.
    let enter = serde_json::from_value(json!({
        "id": "c1", "jobId": a.id, "cmd": "stage.enter",
        "args": {"stage": "design"}, "at": 1,
    }))
    .unwrap();
    t.d.xap(enter).await.unwrap();
    t.d.action("LS-6", UserAction::PauseNow).await.unwrap();
    wait_status(&t.d, "LS-6", Status::Paused).await;
    t.d.action("LS-6", UserAction::Resume).await.unwrap();
    wait_status(&t.d, "LS-6", Status::Running).await;
    let calls = start_calls(&t);
    let last = calls.last().unwrap();
    assert!(
        last.contains("--model opencode/mimo-v2.6-flash-free"),
        "{calls:?}"
    );
    let shown = t.d.action("LS-6", UserAction::Get).await.unwrap();
    assert_eq!(shown.current_agent.as_deref(), Some("a2"));
}

/// A limit on the fallback runtime pauses and waits: a job moves once (R5).
#[tokio::test]
async fn limit_switch_second_limit_waits_without_a_second_switch() {
    let t = limit_daemon(true).await;
    let repo = tempfile::tempdir().unwrap();
    t.d.create_job(switch_job("LS-2", "opencode", json!({}), repo.path()))
        .await
        .unwrap();
    wait_status(&t.d, "LS-2", Status::Running).await;
    *t.drv.screen.lock().unwrap() = "5-hour limit reached ∙ resets 3pm".into();
    t.d.sup.tick(TickKind::ScreenScan);
    for _ in 0..200 {
        if start_calls(&t).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_status(&t.d, "LS-2", Status::Running).await;

    *t.drv.screen.lock().unwrap() = "Error: usage limit reached".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "LS-2", Status::Paused).await;
    let shown = t.d.action("LS-2", UserAction::Get).await.unwrap();
    assert_eq!(shown.runtime.as_deref(), Some("opencode"));
    assert_eq!(shown.limit_wait.unwrap().runtime, "opencode");
    assert!(shown.limit_move.is_some());
    assert_eq!(start_calls(&t).len(), 2);
}

/// Setting off, no fallback, an unusable fallback runtime or a failed write
/// all fall through to the wait (R4, R6): the job stays on its runtime.
#[tokio::test]
async fn limit_switch_unusable_cases_fall_through_to_the_wait() {
    for (on, fallback, name) in [
        (false, "opencode", "LS-3"),       // setting off
        (true, "no-such-runtime", "LS-4"), // not an installed runtime
        (true, "opencode", "LS-5"),        // the hook file cannot be written
    ] {
        let t = limit_daemon(on).await;
        let repo = tempfile::tempdir().unwrap();
        let mut job = switch_job(name, fallback, json!({}), repo.path());
        if name == "LS-5" {
            job.workdir = Some(repo.path().join("missing").to_string_lossy().into_owned());
        }
        t.d.create_job(job).await.unwrap();
        wait_status(&t.d, name, Status::Running).await;
        *t.drv.screen.lock().unwrap() = "5-hour limit reached ∙ resets 3pm".into();
        t.d.sup.tick(TickKind::ScreenScan);
        wait_status(&t.d, name, Status::Paused).await;
        let shown = t.d.action(name, UserAction::Get).await.unwrap();
        assert_eq!(shown.runtime.as_deref(), Some("claude-code"), "{name}");
        assert!(shown.limit_move.is_none(), "{name}");
        assert_eq!(shown.limit_wait.unwrap().runtime, "claude-code", "{name}");
    }
}

/// A stopped agent's screen is its own text about the work, not a banner.
#[tokio::test]
async fn a_stopped_agents_screen_is_not_scanned_for_limits() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("LM-3", 1)).await.unwrap();
    wait_status(&t.d, "LM-3", Status::Running).await;
    let r = rep(&a, "s1", ReportEvent::Stop, 1, Value::Null);
    assert_eq!(t.d.report(r).await, Some(ReportResult::Applied));
    wait_status(&t.d, "LM-3", Status::Idle).await;
    *t.drv.screen.lock().unwrap() = "● The docs say: 5-hour limit reached ∙ resets 3pm".into();
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_status(&t.d, "LM-3", Status::Idle).await;
}

#[tokio::test]
async fn git_auth_failure_on_screen_blocks_with_reason() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("GA-1", 1)).await.unwrap();
    wait_status(&t.d, "GA-1", Status::Running).await;

    *t.drv.screen.lock().unwrap() =
        "$ git push\nfatal: Authentication failed for 'https://github.com/o/r.git/'".into();
    t.d.sup.tick(TickKind::ScreenScan);
    wait_status(&t.d, "GA-1", Status::Blocked).await;
    let shown = t.d.action("GA-1", UserAction::Get).await.unwrap();
    assert_eq!(shown.block_reason.as_deref(), Some("git access"));

    // The screen shows the same failure: no flapping, and the block is not
    // a screen-rule block, so a clean screen does not clear it by itself.
    t.d.sup.tick(TickKind::ScreenScan);
    *t.drv.screen.lock().unwrap() = "working…".into();
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(200)).await;
    wait_status(&t.d, "GA-1", Status::Blocked).await;

    // The agent carrying on clears it.
    let r = rep(&a, "w1", ReportEvent::Working, 1, Value::Null);
    assert_eq!(t.d.report(r).await, Some(ReportResult::Applied));
    wait_status(&t.d, "GA-1", Status::Running).await;
}

#[tokio::test]
async fn a_stopped_agents_screen_is_not_scanned_for_git_failures() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("GA-2", 1)).await.unwrap();
    wait_status(&t.d, "GA-2", Status::Running).await;
    let r = rep(&a, "s1", ReportEvent::Stop, 1, Value::Null);
    assert_eq!(t.d.report(r).await, Some(ReportResult::Applied));
    wait_status(&t.d, "GA-2", Status::Idle).await;

    // The agent's own summary, after it stopped, quoting an auth failure.
    *t.drv.screen.lock().unwrap() =
        "● Point 4: git said \"fatal: Authentication failed\" before the fix.".into();
    t.d.sup.tick(TickKind::ScreenScan);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_status(&t.d, "GA-2", Status::Idle).await;
}

#[tokio::test]
async fn worklog_books_running_time_and_user_time() {
    let t = daemon(4).await;
    t.d.create_job(agent("WL-1", 1)).await.unwrap();
    wait_status(&t.d, "WL-1", Status::Running).await;

    // The first flush only starts the clock; the next books the span.
    t.d.flush_worklog().await;
    t.d.worklog_flushed.store(
        t.d.clock.now() - 60_000,
        std::sync::atomic::Ordering::Relaxed,
    );
    t.d.flush_worklog().await;
    t.d.add_user_time("WL-1", 30_000).await.unwrap();
    t.d.add_user_time("WL-1", 10_000_000).await.unwrap(); // clamped

    let v = t.d.worklog(1, false).await.unwrap();
    let row = &v["days"][0]["tickets"][0];
    assert!(row["agentMs"].as_u64().unwrap() >= 60_000);
    assert_eq!(row["userMs"], 30_000 + 120_000);
    assert_eq!(v["tickets"][0]["job"], "WL-1");
    assert_eq!(v["tickets"][0]["cycleMs"], Value::Null);
}

#[tokio::test]
async fn todos_come_due_notify_once_and_repeat() {
    use xherd_core::todo::TodoStatus;
    use xherd_daemon::todos::TodoInput;
    let t = daemon(4).await;
    let mut rx = t.d.hub.subscribe();
    let now = t.d.clock.now();
    let input = |title: &str, due, repeat| TodoInput {
        title: title.into(),
        note: None,
        due,
        repeat_minutes: repeat,
        condition: None,
        model: None,
    };
    let later =
        t.d.create_todo(input("later", now + 3_600_000, None))
            .await
            .unwrap();
    let once =
        t.d.create_todo(input("renew cert", now - 1, None))
            .await
            .unwrap();
    let again =
        t.d.create_todo(input("water plants", now - 1, Some(60)))
            .await
            .unwrap();
    assert!(t.d.create_todo(input(" ", now, None)).await.is_err());

    t.d.todo_tick().await;
    t.d.todo_tick().await; // a second tick must not notify again
    let mut texts = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { kind, text, .. } = c {
            assert_eq!(kind, "todo");
            texts.push(text);
        }
    }
    texts.sort();
    assert_eq!(texts, ["TODO: renew cert", "TODO: water plants"]);

    let status = |list: &[xherd_core::todo::Todo], id: &str| {
        list.iter().find(|x| x.id == id).unwrap().status
    };
    let list = t.d.todos().await.unwrap();
    assert_eq!(status(&list, &later.id), TodoStatus::Open);
    assert_eq!(status(&list, &once.id), TodoStatus::Due);

    t.d.complete_todo(&once.id).await.unwrap();
    t.d.complete_todo(&again.id).await.unwrap();
    let list = t.d.todos().await.unwrap();
    assert_eq!(status(&list, &once.id), TodoStatus::Done);
    assert_eq!(status(&list, &again.id), TodoStatus::Open, "repeats");

    t.d.reschedule_todo(&once.id, now + 1_000).await.unwrap();
    assert_eq!(
        status(&t.d.todos().await.unwrap(), &once.id),
        TodoStatus::Open
    );
    t.d.delete_todo(&later.id).await.unwrap();
    assert!(t.d.delete_todo(&later.id).await.is_err());
}

/// A fake runtime check: the condition text decides the answer.
fn fake_check(o: &mut Options) {
    let script = r#"case "$1" in
  *MET*) echo 'thinking'; echo 'XHERD_RESULT {"met": true, "summary": "it is"}';;
  *NOT*) echo 'XHERD_RESULT {"met": false, "summary": "not yet"}';;
  *FAIL*) echo 'login needed' >&2; exit 3;;
  *) echo 'no idea';;
esac"#;
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data["terminal"]["check"]["argv"] =
        json!(["sh", "-c", script, "sh", "{prompt}", "{system}"]);
}

#[tokio::test]
async fn todo_conditions_are_checked_and_decide_what_happens() {
    use xherd_core::todo::{CheckOutcome, TodoStatus};
    use xherd_daemon::todos::TodoInput;
    let t = daemon_with(tempfile::tempdir().unwrap(), 4, fake_check).await;
    let mut rx = t.d.hub.subscribe();
    let now = t.d.clock.now();
    let mk = |title: &str, cond: &str| TodoInput {
        title: title.into(),
        note: None,
        due: now,
        repeat_minutes: Some(10),
        condition: Some(cond.into()),
        model: Some("m1".into()),
    };
    let met = t.d.create_todo(mk("met", "MET please")).await.unwrap();
    let not = t.d.create_todo(mk("not", "NOT yet")).await.unwrap();
    let bad = t.d.create_todo(mk("bad", "FAIL it")).await.unwrap();
    let odd = t.d.create_todo(mk("odd", "something")).await.unwrap();
    // A condition without an interval is refused.
    let mut no_interval = mk("x", "MET");
    no_interval.repeat_minutes = None;
    assert!(t.d.create_todo(no_interval).await.is_err());

    t.d.todo_tick().await;
    for _ in 0..200 {
        let l = t.d.todos().await.unwrap();
        if l.iter().all(|x| x.status != TodoStatus::Checking) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let list = t.d.todos().await.unwrap();
    let get = |id: &str| list.iter().find(|x| x.id == id).unwrap().clone();
    let (m, n, b, o) = (get(&met.id), get(&not.id), get(&bad.id), get(&odd.id));
    assert_eq!(m.status, TodoStatus::Due);
    assert_eq!(m.last_check.as_ref().unwrap().outcome, CheckOutcome::Met);
    assert_eq!(m.last_check.unwrap().summary.as_deref(), Some("it is"));
    assert_eq!(n.status, TodoStatus::Open, "not met: rescheduled");
    assert_eq!(n.due, now + 10 * 60_000);
    assert_eq!(b.status, TodoStatus::Error);
    assert!(
        b.last_check
            .unwrap()
            .summary
            .unwrap()
            .contains("login needed")
    );
    assert_eq!(o.status, TodoStatus::Due, "no answer line: you look");
    assert_eq!(o.last_check.unwrap().outcome, CheckOutcome::Unclear);

    // Notifications carry titles only, never what the check said.
    let mut texts = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { text, .. } = c {
            texts.push(text);
        }
    }
    texts.sort();
    assert_eq!(texts, ["TODO check failed: bad", "TODO: met", "TODO: odd"]);

    // Check now: allowed from error, refused for a reminder.
    assert!(t.d.check_todo(&bad.id).await.is_ok());
    let plain =
        t.d.create_todo(TodoInput {
            condition: None,
            model: None,
            ..mk("p", "x")
        })
        .await
        .unwrap();
    assert_eq!(
        t.d.check_todo(&plain.id).await.unwrap_err().code,
        "not_checkable"
    );
}

#[tokio::test]
async fn queued_reports_are_replayed_on_start() {
    let t = daemon(4).await;
    let a = t.d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    // The daemon goes away; hooks queue their reports meanwhile.
    let q = t.d.paths.hook_queue();
    queue::append(
        &q,
        &rep(
            &a,
            "q1",
            ReportEvent::Stop,
            5,
            json!({"message": "all done"}),
        )
        .into(),
    )
    .unwrap();
    queue::append(
        &q,
        &rep(&a, "q0", ReportEvent::Working, 4, Value::Null).into(),
    )
    .unwrap();

    // Restart on the same data dir; the fake session is still alive.
    let o = Options::new(t.drv.clone(), Arc::new(ManualClock::new(2_000_000)));
    let d = Daemon::start(t.d.paths.clone(), o).await.unwrap();
    assert_eq!(
        status(&d, &a.id).await,
        Status::Idle,
        "stop applied, older working ignored"
    );
    assert!(!d.paths.hook_queue().exists());
    assert_eq!(d.replay_queue().await.unwrap(), 0);
}

#[tokio::test]
async fn a_session_over_the_limit_is_paused() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    let cfg = xherd_core::config::Config {
        max_session_minutes: 30,
        ..Default::default()
    };
    paths.ensure().unwrap();
    cfg.save(&paths.config()).unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000));
    let o = Options::new(Arc::new(FakeDriver::default()), clock.clone());
    let d = Daemon::start(paths, o).await.unwrap();
    d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&d, "SC-1", Status::Running).await;

    clock.advance(29 * 60_000);
    d.sup.tick(TickKind::SessionLimit);
    assert_eq!(status(&d, "SC-1").await, Status::Running);

    clock.advance(2 * 60_000);
    d.sup.tick(TickKind::SessionLimit);
    wait_status(&d, "SC-1", Status::Paused).await;
}

#[tokio::test]
async fn token_budget_warns_then_pauses_at_a_stop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    let cfg = xherd_core::config::Config {
        job_token_budget: 1000,
        ..Default::default()
    };
    paths.ensure().unwrap();
    cfg.save(&paths.config()).unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    let transcript = projects.join("p/s1.jsonl");
    let mut o = Options::new(
        Arc::new(FakeDriver::default()),
        Arc::new(ManualClock::new(1_000_000)),
    );
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data["terminal"]["resume"]["transcripts"] = projects.to_string_lossy().into();
    let d = Daemon::start(paths, o).await.unwrap();
    let a = d.create_job(agent("SC-1", 1)).await.unwrap();
    wait_status(&d, "SC-1", Status::Running).await;
    let line =
        |n: u64| format!("{{\"message\":{{\"id\":\"m\",\"usage\":{{\"output_tokens\":{n}}}}}}}\n");
    let stop = |id: &str, seq: u64| {
        rep(
            &a,
            id,
            ReportEvent::Stop,
            seq,
            json!({"session_id": "s1", "message": "ok"}),
        )
    };

    std::fs::write(&transcript, line(850)).unwrap();
    d.report(stop("b1", 1)).await;
    for _ in 0..200 {
        if d.action("SC-1", UserAction::Get)
            .await
            .unwrap()
            .tokens_session
            == 850
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let ag = d.action("SC-1", UserAction::Get).await.unwrap();
    assert_eq!((ag.tokens_total(), ag.budget_warned), (850, true));
    assert_ne!(ag.status, Status::Paused);

    std::fs::write(&transcript, line(1200)).unwrap();
    d.report(stop("b2", 2)).await;
    wait_status(&d, "SC-1", Status::Paused).await;
    let events = d.store.events(&a.id, 50).await.unwrap();
    assert!(events.iter().any(|e| e.kind == "budget-exhausted"));
}

/// Each job's daily usage is recorded under `job:<name>`, next to `all` and
/// its saved agent's `agent:<id>`.
#[tokio::test]
async fn usage_is_recorded_per_job_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    paths.ensure().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    let transcript = projects.join("p/s1.jsonl");
    let mut o = Options::new(
        Arc::new(FakeDriver::default()),
        Arc::new(ManualClock::new(1_000_000)),
    );
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data["terminal"]["resume"]["transcripts"] = projects.to_string_lossy().into();
    let d = Daemon::start(paths, o).await.unwrap();
    let mut job = agent("SC-1", 1);
    let dev: xherd_core::agent_def::JobAgent = serde_json::from_value(
        json!({"id": "ag-dev", "name": "dev", "version": 1, "runtime": "claude-code"}),
    )
    .unwrap();
    job.agents.insert(dev.id.clone(), dev);
    job.current_agent = Some("ag-dev".into());
    let a = d.create_job(job).await.unwrap();
    wait_status(&d, "SC-1", Status::Running).await;
    let today = xherd_core::usage::day(d.clock.now());
    let line =
        |n: u64| format!("{{\"message\":{{\"id\":\"m\",\"usage\":{{\"output_tokens\":{n}}}}}}}\n");
    for (seq, (id, n)) in [("u1", 300), ("u2", 500)].into_iter().enumerate() {
        std::fs::write(&transcript, line(n)).unwrap();
        d.report(rep(
            &a,
            id,
            ReportEvent::Stop,
            seq as u64 + 1,
            json!({"session_id": "s1", "message": "ok"}),
        ))
        .await;
        for _ in 0..200 {
            // The agent row is the last of on_usage's writes.
            if d.store.usage("agent:ag-dev", &today).await.unwrap() == n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert_eq!(d.store.usage("job:SC-1", &today).await.unwrap(), 500);
    assert_eq!(d.store.usage("all", &today).await.unwrap(), 500);
    assert_eq!(d.store.usage("agent:ag-dev", &today).await.unwrap(), 500);
}

/// The usage report: N zero-filled days ending today, totals, budget, the top
/// ten jobs and agents by tokens then name, shares, and `lifetime` only for a
/// job that still exists.
#[tokio::test]
async fn usage_report_shapes_days_totals_and_top_lists() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    let cfg = xherd_core::config::Config {
        daily_token_budget: 500,
        ..Default::default()
    };
    paths.ensure().unwrap();
    cfg.save(&paths.config()).unwrap();
    let clock = Arc::new(ManualClock::new(400 * 86_400_000));
    let o = Options::new(Arc::new(FakeDriver::default()), clock.clone());
    let d = Daemon::start(paths, o).await.unwrap();
    let now = d.clock.now();
    let day = |i: i64| xherd_core::usage::day(now - i * 86_400_000);

    let mut live = agent("live", 1);
    live.tokens_base = 777;
    d.create_job(live).await.unwrap();
    let mut def: xherd_core::agent_def::AgentDef = serde_json::from_value(json!({
        "name": "acme-sdd-architect",
        "runtime": "claude-code",
        "source": "acme-sdd",
    }))
    .unwrap();
    def.id = "ag-acme".into();
    d.store.put_agent_def(&def).await.unwrap();

    let s = &d.store;
    s.add_usage("all", &day(0), 300).await.unwrap();
    s.add_usage("all", &day(2), 600).await.unwrap();
    s.add_usage("all", &day(7), 9999).await.unwrap(); // outside a 7-day period
    s.add_usage("job:live", &day(0), 100).await.unwrap();
    s.add_usage("job:live", &day(7), 5000).await.unwrap();
    s.add_usage("job:gone", &day(2), 200).await.unwrap();
    for i in 0..11 {
        s.add_usage(&format!("job:j{i:02}"), &day(1), 10)
            .await
            .unwrap();
    }
    s.add_usage("agent:ag-acme", &day(0), 150).await.unwrap();
    s.add_usage("agent:ag-old", &day(1), 150).await.unwrap();

    let v = d.usage_report(7).await.unwrap();
    let days = v["days"].as_array().unwrap();
    assert_eq!(days.len(), 7);
    assert_eq!(days[0], json!({"day": day(6), "tokens": 0}));
    assert_eq!(days[4], json!({"day": day(2), "tokens": 600}));
    assert_eq!(days[6], json!({"day": day(0), "tokens": 300}));
    assert_eq!(
        (v["total"].clone(), v["today"].clone()),
        (json!(900), json!(300))
    );
    assert_eq!(v["dailyBudget"], 500);

    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 10);
    assert_eq!(jobs[0]["name"], "gone");
    assert_eq!(jobs[0]["lifetime"], Value::Null);
    assert!((jobs[0]["share"].as_f64().unwrap() - 200.0 / 900.0).abs() < 1e-9);
    assert_eq!(jobs[1]["name"], "live");
    assert_eq!(
        (jobs[1]["tokens"].clone(), jobs[1]["lifetime"].clone()),
        (json!(100), json!(777))
    );
    // Ties by name: j00..j07 make the cut, j08..j10 do not.
    assert_eq!(jobs[2]["name"], "j00");
    assert_eq!(jobs[9]["name"], "j07");

    let agents = v["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0]["id"], "ag-acme");
    assert_eq!(agents[0]["name"], "acme-sdd-architect");
    assert_eq!(agents[0]["label"], "architect");
    assert_eq!(agents[1]["name"], "ag-old");

    let empty = d.usage_report(0).await.unwrap();
    assert_eq!(empty["days"].as_array().unwrap().len(), 1);
}

/// Git-access tokens and plugin secrets share `secrets.json`: saves made at
/// the same time keep both changes.
#[tokio::test]
async fn concurrent_secret_saves_keep_each_other() {
    let t = daemon(1).await;
    let (a, b) = (t.d.clone(), t.d.clone());
    let plugin = tokio::task::spawn_blocking(move || {
        for i in 0..40 {
            let v =
                std::collections::BTreeMap::from([("token".to_string(), Some(format!("p{i}")))]);
            a.set_plugin_secrets("github", v).unwrap();
        }
    });
    let hosts = tokio::task::spawn_blocking(move || {
        for i in 0..40 {
            let u: xherd_daemon::git_access::HostsUpdate = serde_json::from_value(json!({
                "hosts": [],
                "tokens": {"git.example.com": format!("g{i}")}
            }))
            .unwrap();
            b.set_git_hosts(u).unwrap();
        }
    });
    plugin.await.unwrap();
    hosts.await.unwrap();
    let s = xherd_core::config::Secrets::load(&t.d.paths.secrets()).unwrap();
    assert_eq!(s.for_plugin("github")["token"], "p39");
    assert_eq!(s.git_token("git.example.com").as_deref(), Some("g39"));
}

/// Migration 2 (issue #141): a database written before the rename opens, its
/// job resumes and its history (events, approvals) is still there.
#[tokio::test]
async fn a_version_1_database_opens_and_its_job_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    paths.ensure().unwrap();
    let mut job = agent("SC-1", 1);
    job.status = Status::Paused;
    xherd_store::write_version_1_database(&paths.db(), &job).unwrap();
    let t = daemon_with(dir, 4, |_| {}).await;
    assert_eq!(status(&t.d, "SC-1").await, Status::Paused);
    t.d.action("SC-1", UserAction::Resume).await.unwrap();
    wait_status(&t.d, "SC-1", Status::Running).await;
    assert!(t.d.store.approved(&job.id, "spec.md", "h").await.unwrap());
    let ev = t.d.store.events(&job.id, 20).await.unwrap();
    assert!(ev.iter().any(|e| e.kind == "user.pause"));
    assert!(ev.iter().any(|e| e.kind == "user.resume"));
}

fn of_agent(name: &str, created: i64, def: &xherd_core::agent_def::AgentDef) -> Job {
    let mut j = agent(name, created);
    j.set_agent(def.snapshot());
    j
}

#[tokio::test]
async fn an_agents_max_live_jobs_holds_its_next_job_back() {
    let t = daemon(5).await;
    let def: xherd_core::agent_def::AgentDef = serde_json::from_value(json!({
        "name": "reviewer",
        "runtime": "claude-code",
        "maxLiveJobs": 1,
    }))
    .unwrap();
    let def = t.d.create_agent(def).await.unwrap().def;

    t.d.create_job(of_agent("R-1", 1, &def)).await.unwrap();
    t.d.create_job(of_agent("R-2", 2, &def)).await.unwrap();
    // A job without an agent is not held, and does not wait behind R-2.
    t.d.create_job(agent("FREE-1", 3)).await.unwrap();
    wait_status(&t.d, "R-1", Status::Running).await;
    wait_status(&t.d, "FREE-1", Status::Running).await;
    assert_eq!(status(&t.d, "R-2").await, Status::Queued);

    // R-2 starts once R-1 leaves a live status.
    t.d.action("R-1", UserAction::Pause).await.unwrap();
    wait_status(&t.d, "R-2", Status::Running).await;

    // Raising the limit starts the next one at once.
    t.d.create_job(of_agent("R-3", 4, &def)).await.unwrap();
    assert_eq!(status(&t.d, "R-3").await, Status::Queued);
    let mut raised = def.clone();
    raised.max_live_jobs = 2;
    t.d.update_agent(&def.id, raised).await.unwrap();
    wait_status(&t.d, "R-3", Status::Running).await;
}

/// A running job attached to an agent counts against its `maxLiveJobs` at
/// once, not from its next spawn.
#[tokio::test]
async fn attaching_a_running_job_counts_it_against_the_agents_limit() {
    let t = daemon(5).await;
    let def: xherd_core::agent_def::AgentDef = serde_json::from_value(json!({
        "name": "reviewer",
        "runtime": "claude-code",
        "maxLiveJobs": 1,
    }))
    .unwrap();
    let def = t.d.create_agent(def).await.unwrap().def;

    t.d.create_job(agent("FREE-1", 1)).await.unwrap();
    wait_status(&t.d, "FREE-1", Status::Running).await;
    t.d.action(
        "FREE-1",
        UserAction::AttachAgent {
            snapshot: Box::new(def.snapshot()),
        },
    )
    .await
    .unwrap();

    // FREE-1 holds the agent's only slot, so its next job waits.
    t.d.create_job(of_agent("R-1", 2, &def)).await.unwrap();
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(status(&t.d, "R-1").await, Status::Queued);

    // It starts once FREE-1 leaves a live status.
    t.d.action("FREE-1", UserAction::Pause).await.unwrap();
    wait_status(&t.d, "R-1", Status::Running).await;
}

#[tokio::test]
async fn worklog_and_tokens_are_kept_per_saved_agent() {
    let t = daemon(4).await;
    let def: xherd_core::agent_def::AgentDef = serde_json::from_value(json!({
        "name": "reviewer",
        "runtime": "claude-code",
    }))
    .unwrap();
    let def = t.d.create_agent(def).await.unwrap().def;
    t.d.create_job(of_agent("WA-1", 1, &def)).await.unwrap();
    t.d.create_job(agent("WA-2", 2)).await.unwrap();
    wait_status(&t.d, "WA-1", Status::Running).await;
    wait_status(&t.d, "WA-2", Status::Running).await;

    t.d.flush_worklog().await;
    t.d.worklog_flushed.store(
        t.d.clock.now() - 60_000,
        std::sync::atomic::Ordering::Relaxed,
    );
    t.d.flush_worklog().await;
    t.d.add_user_time("WA-1", 30_000).await.unwrap();
    t.d.add_user_time("WA-2", 10_000).await.unwrap();

    // By ticket: the agent's own rows never show up as a ticket.
    let v = t.d.worklog(1, false).await.unwrap();
    let tickets = v["days"][0]["tickets"].as_array().unwrap();
    assert!(tickets.iter().all(|r| r["ticket"] != "reviewer"));
    assert!(
        tickets
            .iter()
            .all(|r| !r["ticket"].as_str().unwrap().starts_with("agent:"))
    );

    // By agent: only the job that came from it, under its name.
    let v = t.d.worklog(1, true).await.unwrap();
    let rows = v["days"][0]["tickets"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["ticket"], "reviewer");
    assert!(rows[0]["agentMs"].as_u64().unwrap() >= 60_000);
    assert_eq!(rows[0]["userMs"], 30_000);
    assert_eq!(rows[0]["label"], "reviewer");

    // Tokens recorded under `agent:<id>` show as the agent's tokens today.
    let today = xherd_core::usage::day(t.d.clock.now());
    t.d.store
        .add_usage(&format!("agent:{}", def.id), &today, 1234)
        .await
        .unwrap();
    assert_eq!(t.d.agent("reviewer").await.unwrap().tokens_today, 1234);
}

#[tokio::test]
async fn worklog_by_agent_labels_a_plugin_agent_without_its_prefix() {
    let t = daemon(4).await;
    let mut def: xherd_core::agent_def::AgentDef = serde_json::from_value(json!({
        "name": "acme-sdd-architect",
        "runtime": "claude-code",
        "source": "acme-sdd",
    }))
    .unwrap();
    def.id = "ag-acme".into();
    t.d.store.put_agent_def(&def).await.unwrap();
    let today = xherd_core::usage::day(t.d.clock.now());
    t.d.store
        .add_worklog(&today, "agent:ag-acme", "user", 5_000)
        .await
        .unwrap();
    let v = t.d.worklog(1, true).await.unwrap();
    let rows = v["days"][0]["tickets"].as_array().unwrap();
    assert_eq!(rows[0]["ticket"], "acme-sdd-architect");
    assert_eq!(rows[0]["label"], "architect");
}
