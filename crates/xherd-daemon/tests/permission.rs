//! Permission requests from the runtime's hook: a card, a block, the user's answer (R19, R20).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use xherd_core::chat::{AnsweredFrom, ChatBody, PermOption, Resolution};
use xherd_core::paths::Paths;
use xherd_core::report::{Report, ReportEvent};
use xherd_core::{Job, Status};
use xherd_daemon::chat::ChatLog;
use xherd_daemon::*;

#[allow(dead_code)]
struct T {
    _dir: tempfile::TempDir,
    d: Daemon,
    drv: Arc<FakeDriver>,
    job: Job,
    transcript: PathBuf,
}

fn options(drv: &Arc<FakeDriver>, projects: &std::path::Path) -> Options {
    let mut o = Options::new(drv.clone(), Arc::new(ManualClock::new(1_000_000)));
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data["terminal"]["resume"]["transcripts"] = projects.to_string_lossy().into();
    o
}

fn report(job: &Job, id: &str, event: ReportEvent, seq: u64, payload: Value) -> Report {
    Report {
        id: id.into(),
        job_id: job.id.clone(),
        event,
        payload,
        seq,
        at: 0,
    }
}

async fn wait_status(d: &Daemon, who: &str, want: Status) {
    for _ in 0..200 {
        if d.action(who, UserAction::Get).await.unwrap().status == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{who} never reached {want}");
}

/// A running job with session `s1`, whose transcript is in a temp folder.
async fn running() -> T {
    running_waiting(0).await
}

/// The same, with `permissionWaitSec` set (below the setting's own minimum;
/// 0 is no limit).
async fn running_waiting(wait_sec: u64) -> T {
    running_config(xherd_core::config::Config {
        permission_wait_sec: wait_sec,
        ..Default::default()
    })
    .await
}

async fn running_config(config: xherd_core::config::Config) -> T {
    running_job(config, |_| {}).await
}

async fn running_job(config: xherd_core::config::Config, tweak: impl FnOnce(&mut Job)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path());
    paths.ensure().unwrap();
    config.save(&paths.config()).unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    let drv = Arc::new(FakeDriver::default());
    let d = Daemon::start(paths, options(&drv, &projects))
        .await
        .unwrap();
    let mut j = Job::new("SC-1", 1);
    j.workdir = Some("/tmp".into());
    j.launch = Some(vec!["fake-runtime".into()]);
    tweak(&mut j);
    let job = d.create_job(j).await.unwrap();
    wait_status(&d, "SC-1", Status::Running).await;
    d.report(report(
        &job,
        "r1",
        ReportEvent::SessionStart,
        1,
        json!({"session_id": "s1"}),
    ))
    .await;
    T {
        transcript: projects.join("p/s1.jsonl"),
        _dir: dir,
        d,
        drv,
        job,
    }
}

fn request(t: &T, tool: &str, suggestions: bool) -> tokio::task::JoinHandle<Option<PermOption>> {
    let sup = t.d.sup.clone();
    let id = t.job.id.clone();
    let tool = tool.to_string();
    tokio::spawn(async move {
        sup.permission(
            &id,
            PermRequest {
                tool,
                input: json!({"command": "rm -rf target"}),
                suggestions,
                agent_id: None,
            },
        )
        .await
    })
}

async fn job(t: &T) -> Job {
    t.d.action("SC-1", UserAction::Get).await.unwrap()
}

/// Waits until `n` cards wait; returns their ids.
async fn cards(t: &T, n: usize) -> Vec<String> {
    for _ in 0..400 {
        let j = job(t).await;
        if j.waiting.len() == n {
            return j.waiting.iter().map(|w| w.id.clone()).collect();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never {n} cards");
}

async fn answer(t: &T, pid: &str, answer: PermOption) -> Result<Job, ActionError> {
    t.d.action(
        "SC-1",
        UserAction::Permission {
            pid: pid.into(),
            answer,
            from: AnsweredFrom::Chat,
        },
    )
    .await
}

#[tokio::test]
async fn a_request_blocks_the_job_and_the_answer_reaches_the_hook() {
    let t = running().await;
    t.d.sup.tick(TickKind::ScreenScan);
    let hook = request(&t, "Bash", true);
    let ids = cards(&t, 1).await;
    let j = job(&t).await;
    assert_eq!(j.status, Status::Blocked);
    assert_eq!(j.block_reason.as_deref(), Some("permission"));
    assert!(!j.screen_blocked);
    assert_eq!(
        j.waiting[0].options,
        vec![PermOption::Allow, PermOption::AllowAlways, PermOption::Deny]
    );
    assert_eq!(j.waiting[0].summary, "Bash: rm -rf target");

    let j = answer(&t, &ids[0], PermOption::AllowAlways).await.unwrap();
    assert_eq!(hook.await.unwrap(), Some(PermOption::AllowAlways));
    assert_eq!(j.status, Status::Running);
    assert!(j.waiting.is_empty());
    assert!(j.block_reason.is_none());

    assert_eq!(
        logged(&t.d, &t.job, "permission.asked").await,
        [json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target"})]
    );
    assert_eq!(
        logged(&t.d, &t.job, "user.permission").await,
        [
            json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target",
            "answer": "allow-always", "from": "chat"})
        ]
    );
    assert!(logged(&t.d, &t.job, "permission.ended").await.is_empty());

    // The chat log holds the card waiting, then answered, under one id.
    let log = ChatLog::new(&t.d.paths, &t.job.id).replay(0);
    let states: Vec<&Resolution> = log
        .iter()
        .filter_map(|e| match &e.body {
            ChatBody::Permission { id, state, .. } if *id == ids[0] => Some(state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            &Resolution::Waiting,
            &Resolution::Answered {
                answer: "allow-always".into(),
                from: AnsweredFrom::Chat
            }
        ]
    );
}

#[tokio::test]
async fn deny_is_an_answer_and_no_suggestions_means_no_allow_always() {
    let t = running().await;
    let hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;
    assert_eq!(job(&t).await.waiting[0].options.len(), 2);
    let e = answer(&t, &ids[0], PermOption::AllowAlways)
        .await
        .unwrap_err();
    assert_eq!(e.code, "not_offered");
    answer(&t, &ids[0], PermOption::Deny).await.unwrap();
    assert_eq!(hook.await.unwrap(), Some(PermOption::Deny));
    let e = answer(&t, &ids[0], PermOption::Deny).await.unwrap_err();
    assert_eq!(e.code, "already_answered");
}

#[tokio::test]
async fn the_job_runs_again_only_after_the_last_of_two_requests() {
    let t = running().await;
    let first = request(&t, "Bash", false);
    cards(&t, 1).await;
    let second = request(&t, "Edit", false);
    let ids = cards(&t, 2).await;
    assert_eq!(job(&t).await.block_reason.as_deref(), Some("2 permissions"));

    // A tool that was allowed finishes: its post-tool-use must not unblock the other.
    t.d.report(report(&t.job, "r2", ReportEvent::PostToolUse, 2, json!({})))
        .await;
    assert_eq!(job(&t).await.status, Status::Blocked);

    let j = answer(&t, &ids[0], PermOption::Allow).await.unwrap();
    assert_eq!(j.status, Status::Blocked);
    assert_eq!(j.block_reason.as_deref(), Some("permission"));
    assert_eq!(first.await.unwrap(), Some(PermOption::Allow));

    let j = answer(&t, &ids[1], PermOption::Deny).await.unwrap();
    assert_eq!(j.status, Status::Running);
    assert_eq!(second.await.unwrap(), Some(PermOption::Deny));
}

#[tokio::test]
async fn xherd_does_not_decide_a_question_or_an_unknown_job() {
    let t = running().await;
    assert_eq!(request(&t, "AskUserQuestion", false).await.unwrap(), None);
    assert!(job(&t).await.waiting.is_empty());
    assert_eq!(
        t.d.permission_request(
            "nope",
            PermRequest {
                tool: "Bash".into(),
                input: json!({}),
                suggestions: false,
                agent_id: None,
            }
        )
        .await,
        None
    );
}

#[tokio::test]
async fn a_job_that_is_not_live_gets_no_card() {
    let t = running().await;
    t.d.action("SC-1", UserAction::PauseNow).await.unwrap();
    assert_eq!(request(&t, "Bash", false).await.unwrap(), None);
    assert!(job(&t).await.waiting.is_empty());
}

/// The payloads of the job's Activity entries of one kind (R9).
async fn logged(d: &Daemon, job: &Job, kind: &str) -> Vec<Value> {
    d.store
        .events(&job.id, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == kind)
        .filter_map(|e| e.payload)
        .collect()
}

fn states(t: &T, pid: &str) -> Vec<Resolution> {
    ChatLog::new(&t.d.paths, &t.job.id)
        .replay(0)
        .into_iter()
        .filter_map(|e| match e.body {
            ChatBody::Permission { id, state, .. } if id == pid => Some(state),
            _ => None,
        })
        .collect()
}

/// The request got no decision and its card is gone, ended with the session.
async fn assert_session_ended(t: &T, hook: tokio::task::JoinHandle<Option<PermOption>>, pid: &str) {
    assert_eq!(hook.await.unwrap(), None);
    cards(t, 0).await;
    assert_eq!(
        states(t, pid),
        vec![Resolution::Waiting, Resolution::SessionEnded]
    );
    assert_eq!(
        logged(&t.d, &t.job, "permission.ended").await,
        [
            json!({"pid": pid, "tool": "Bash", "summary": "Bash: rm -rf target", "how": "session-end"})
        ]
    );
    let e = answer(t, pid, PermOption::Allow).await.unwrap_err();
    assert_eq!(e.code, "already_answered");
}

/// A running job with one waiting request whose chat log is followed.
async fn waiting_request() -> (T, tokio::task::JoinHandle<Option<PermOption>>, Vec<String>) {
    let t = running().await;
    t.d.sup.tick(TickKind::ScreenScan);
    let hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;
    (t, hook, ids)
}

#[tokio::test]
async fn a_pause_ends_the_request_with_no_decision() {
    let (t, hook, ids) = waiting_request().await;
    t.d.action("SC-1", UserAction::PauseNow).await.unwrap();
    assert_session_ended(&t, hook, &ids[0]).await;
}

#[tokio::test]
async fn a_cancel_ends_the_request_with_no_decision() {
    let (t, hook, ids) = waiting_request().await;
    t.d.action(
        "SC-1",
        UserAction::Cancel {
            remove_worktree: false,
        },
    )
    .await
    .unwrap();
    assert_session_ended(&t, hook, &ids[0]).await;
}

#[tokio::test]
async fn a_lost_session_ends_the_request_also_when_it_is_resumed() {
    let (t, hook, ids) = waiting_request().await;
    // The session is not among the live ones: it is lost and resumed at once.
    t.d.sup.reconcile(Vec::new(), false);
    assert_session_ended(&t, hook, &ids[0]).await;
    assert!(job(&t).await.status.is_live());
}

/// A killed session takes its hook with it, before the reconcile notices.
#[tokio::test]
async fn a_dropped_request_of_a_dead_session_is_not_answered_in_the_terminal() {
    let (t, hook, ids) = waiting_request().await;
    t.drv.alive.lock().unwrap().clear();
    hook.abort();
    let _ = hook.await;
    t.d.sup.tick(TickKind::ScreenScan);
    cards(&t, 0).await;
    assert_eq!(
        states(&t, &ids[0]),
        vec![Resolution::Waiting, Resolution::SessionEnded]
    );
    assert_eq!(
        logged(&t.d, &t.job, "permission.ended").await,
        [
            json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target", "how": "session-end"})
        ]
    );
}

#[tokio::test]
async fn a_timed_out_request_gets_none_and_the_job_stays_blocked_until_a_hook() {
    let t = running_waiting(1).await;
    t.d.sup.tick(TickKind::ScreenScan);
    let hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;
    assert_eq!(hook.await.unwrap(), None);
    let j = job(&t).await;
    assert!(j.waiting.is_empty());
    assert_eq!(j.status, Status::Blocked);
    assert_eq!(
        j.block_reason.as_deref(),
        Some("permission: answer in the terminal")
    );
    assert_eq!(
        states(&t, &ids[0]),
        vec![Resolution::Waiting, Resolution::TimedOut]
    );
    assert_eq!(
        logged(&t.d, &t.job, "permission.ended").await,
        [
            json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target", "how": "time-limit"})
        ]
    );
    let e = answer(&t, &ids[0], PermOption::Allow).await.unwrap_err();
    assert_eq!(e.code, "already_answered");

    t.d.report(report(&t.job, "r2", ReportEvent::PostToolUse, 2, json!({})))
        .await;
    assert_eq!(job(&t).await.status, Status::Running);
}

/// #391 R1, R2: with no limit no timer ends the request, and a late answer
/// still reaches the hook.
#[tokio::test]
async fn a_request_with_no_limit_is_answered_late() {
    let t = running().await;
    let hook = request(&t, "Bash", false);
    let pid = cards(&t, 1).await.remove(0);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(cards(&t, 1).await, std::slice::from_ref(&pid));
    assert!(!hook.is_finished());
    answer(&t, &pid, PermOption::Allow).await.unwrap();
    assert_eq!(hook.await.unwrap(), Some(PermOption::Allow));
}

#[tokio::test]
async fn a_dropped_request_leaves_waiting_and_is_resolved_in_the_terminal() {
    let t = running().await;
    t.d.sup.tick(TickKind::ScreenScan);
    let hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;
    // The CLI's request broke: nobody waits for the answer any more.
    hook.abort();
    for _ in 0..200 {
        t.d.sup.tick(TickKind::ScreenScan);
        if job(&t).await.waiting.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let j = job(&t).await;
    assert!(j.waiting.is_empty());
    assert_eq!(j.status, Status::Blocked);
    assert_eq!(
        states(&t, &ids[0]),
        vec![Resolution::Waiting, Resolution::InTerminal]
    );
    assert_eq!(
        logged(&t.d, &t.job, "permission.ended").await,
        [
            json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target", "how": "in-terminal"})
        ]
    );
}

#[tokio::test]
async fn a_request_that_waits_at_a_restart_is_lost() {
    let t = running().await;
    t.d.sup.tick(TickKind::ScreenScan);
    let _hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;

    let projects = t
        .transcript
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let d = Daemon::start(t.d.paths.clone(), options(&t.drv, &projects))
        .await
        .unwrap();
    let mut j = d.action("SC-1", UserAction::Get).await.unwrap();
    for _ in 0..200 {
        if j.waiting.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
        j = d.action("SC-1", UserAction::Get).await.unwrap();
    }
    assert!(j.waiting.is_empty());
    assert_eq!(j.status, Status::Blocked);
    assert_eq!(
        j.block_reason.as_deref(),
        Some("permission: answer in the terminal")
    );
    assert_eq!(
        states(&t, &ids[0]),
        vec![Resolution::Waiting, Resolution::Lost]
    );
    assert_eq!(
        logged(&d, &t.job, "permission.ended").await,
        [
            json!({"pid": ids[0], "tool": "Bash", "summary": "Bash: rm -rf target", "how": "restart"})
        ]
    );
}

#[tokio::test]
async fn a_request_past_the_limit_is_logged_as_not_shown() {
    let t = running().await;
    let mut hooks = Vec::new();
    for n in 1..=16 {
        hooks.push(request(&t, "Bash", false));
        cards(&t, n).await;
    }
    assert_eq!(request(&t, "Bash", false).await.unwrap(), None);
    cards(&t, 16).await;
    assert_eq!(logged(&t.d, &t.job, "permission.asked").await.len(), 16);
    assert_eq!(
        logged(&t.d, &t.job, "permission.ended").await,
        [json!({"tool": "Bash", "summary": "Bash: rm -rf target", "how": "not-shown"})]
    );
}

/// A request for `Bash` `rm -rf target` from the given agent.
fn request_from(t: &T, agent: &str) -> tokio::task::JoinHandle<Option<PermOption>> {
    let sup = t.d.sup.clone();
    let id = t.job.id.clone();
    let agent_id = Some(agent.to_string());
    tokio::spawn(async move {
        sup.permission(
            &id,
            PermRequest {
                tool: "Bash".into(),
                input: json!({"command": "rm -rf target"}),
                suggestions: false,
                agent_id,
            },
        )
        .await
    })
}

fn tool_ran(command: &str, agent: Option<&str>) -> Value {
    let mut p = json!({"tool_name": "Bash", "tool_input": {"command": command},
        "tool_use_id": "t1"});
    if let Some(a) = agent {
        p["agent_id"] = a.into();
    }
    p
}

#[tokio::test]
async fn the_report_of_the_same_call_ends_the_card_as_answered_in_the_terminal() {
    let (t, hook, ids) = waiting_request().await;
    t.d.report(report(
        &t.job,
        "r2",
        ReportEvent::PostToolUse,
        2,
        tool_ran("rm -rf target", None),
    ))
    .await;
    assert_eq!(hook.await.unwrap(), None);
    let j = job(&t).await;
    assert!(j.waiting.is_empty());
    assert_eq!(j.status, Status::Running);
    assert!(j.block_reason.is_none());
    assert_eq!(
        states(&t, &ids[0]),
        vec![Resolution::Waiting, Resolution::InTerminal]
    );
}

#[tokio::test]
async fn another_call_or_another_agent_keeps_the_card() {
    let t = running().await;
    let main = request(&t, "Bash", false);
    let first = cards(&t, 1).await;
    let sub = request_from(&t, "a1");
    let ids = cards(&t, 2).await;
    let others = [
        tool_ran("ls", None),
        tool_ran("rm -rf target", Some("a2")),
        json!({"tool_name": "Edit", "tool_input": {"command": "rm -rf target"}}),
    ];
    for (i, payload) in others.into_iter().enumerate() {
        let seq = 2 + i as u64;
        t.d.report(report(
            &t.job,
            &format!("r{seq}"),
            ReportEvent::PostToolUse,
            seq,
            payload,
        ))
        .await;
    }
    assert_eq!(cards(&t, 2).await, ids);

    // The sub-agent's call ran: only its card ends, not the older one.
    t.d.report(report(
        &t.job,
        "r9",
        ReportEvent::PostToolUse,
        9,
        tool_ran("rm -rf target", Some("a1")),
    ))
    .await;
    assert_eq!(cards(&t, 1).await, first);
    assert_eq!(sub.await.unwrap(), None);
    assert_eq!(job(&t).await.status, Status::Blocked);
    main.abort();
}

#[tokio::test]
async fn a_stop_ends_the_cards_only_with_no_background_task() {
    for event in [ReportEvent::Stop, ReportEvent::Idle] {
        let (t, hook, ids) = waiting_request().await;
        let busy = json!({"background_tasks": [{"status": "running"}]});
        t.d.report(report(&t.job, "r2", event, 2, busy)).await;
        assert_eq!(cards(&t, 1).await, ids);

        // A background shell never asks: it does not keep the card.
        let shell = json!({"background_tasks": [{"status": "running", "type": "shell"}]});
        t.d.report(report(&t.job, "r3", event, 3, shell)).await;
        assert_eq!(hook.await.unwrap(), None);
        cards(&t, 0).await;
        assert_eq!(
            states(&t, &ids[0]),
            vec![Resolution::Waiting, Resolution::InTerminal]
        );
        assert_ne!(job(&t).await.status, Status::Blocked);
    }
}

/// #391 R9: an ACP job has no terminal, so a card left when its turn ends was
/// not answered there.
#[tokio::test]
async fn an_acp_turn_end_does_not_record_an_answer_in_the_terminal() {
    let t = running_job(Default::default(), |j| {
        j.driver = xherd_core::job::Driver::Acp;
    })
    .await;
    // An ACP job's chat log starts with its first update.
    let update = json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "Starting"}});
    t.d.sup
        .acp_update(&t.job.id, AcpEvent::Update(update.to_string()));
    let hook = request(&t, "Bash", false);
    let ids = cards(&t, 1).await;

    t.d.report(report(&t.job, "r2", ReportEvent::Stop, 2, Value::Null))
        .await;
    assert_session_ended(&t, hook, &ids[0]).await;
}

#[tokio::test]
async fn the_job_stays_blocked_when_the_turn_ends_and_a_sub_agent_waits() {
    let t = running().await;
    let hook = request_from(&t, "a1");
    let ids = cards(&t, 1).await;
    let busy = json!({"background_tasks": [{"status": "running"}], "message": "Which one?"});
    t.d.report(report(&t.job, "r2", ReportEvent::Stop, 2, busy))
        .await;
    assert_eq!(job(&t).await.status, Status::Blocked);
    assert_eq!(cards(&t, 1).await, ids);

    answer(&t, &ids[0], PermOption::Allow).await.unwrap();
    assert_eq!(hook.await.unwrap(), Some(PermOption::Allow));
    assert_eq!(job(&t).await.status, Status::Running);
}

/// The `waiting` notices on the hub so far.
fn waiting_notices(
    rx: &mut tokio::sync::broadcast::Receiver<xherd_daemon::support::Change>,
) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { kind, text, .. } = c
            && kind == "waiting"
        {
            out.push(text);
        }
    }
    out
}

fn muted() -> xherd_core::config::Config {
    xherd_core::config::Config {
        muted_notifications: vec!["waiting".into()],
        ..Default::default()
    }
}

#[tokio::test]
async fn a_permission_request_sends_one_waiting_notice() {
    let t = running().await;
    let mut rx = t.d.hub.subscribe();
    let hook = request(&t, "Bash", true);
    cards(&t, 1).await;
    assert_eq!(
        waiting_notices(&mut rx),
        ["SC-1: wants to use Bash: Bash: rm -rf target"]
    );
    hook.abort();
}

/// Every notice on the hub so far, as `(kind, text)`.
fn all_notices(
    rx: &mut tokio::sync::broadcast::Receiver<xherd_daemon::support::Change>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let xherd_daemon::support::Change::Notify { kind, text, .. } = c {
            out.push((kind, text));
        }
    }
    out
}

#[tokio::test]
async fn a_permission_request_sends_one_notice() {
    let t = running().await;
    let mut rx = t.d.hub.subscribe();
    let hook = request(&t, "Bash", true);
    cards(&t, 1).await;
    wait_status(&t.d, "SC-1", Status::Blocked).await;
    let notices = all_notices(&mut rx);
    assert_eq!(
        notices.iter().map(|n| n.0.as_str()).collect::<Vec<_>>(),
        ["waiting"],
        "one request, one notice: {notices:?}"
    );
    hook.abort();
}

#[tokio::test]
async fn a_muted_waiting_kind_sends_no_permission_notice() {
    let t = running_config(muted()).await;
    let mut rx = t.d.hub.subscribe();
    let hook = request(&t, "Bash", true);
    cards(&t, 1).await;
    assert!(waiting_notices(&mut rx).is_empty());
    hook.abort();
}

/// #391 R6: a new step's session ends the cards of the old one. A permission
/// request blocks the job, which then cannot be approved, so only a question
/// card can still wait at that point.
#[tokio::test]
async fn a_new_step_ends_a_waiting_card() {
    let wt = tempfile::tempdir().unwrap();
    let spec = wt.path().join(".xherd/spec");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(
        spec.join("memory.md"),
        "## State\nspec\n## Decisions\nnone\n## Code map\nnone\n## Watch out\nnone\n",
    )
    .unwrap();
    std::fs::write(spec.join("spec.md"), "# Spec\n").unwrap();
    let t = running_job(Default::default(), |j| {
        j.workdir = Some(wt.path().to_string_lossy().into_owned());
        j.pack = Some("xherd".into());
        j.flow = Some("feature".into());
    })
    .await;
    let gate = json!({"id": "c1", "jobId": t.job.id, "cmd": "gate.open",
        "args": {"stage": "spec"}, "at": 1});
    t.d.xap(serde_json::from_value(gate).unwrap())
        .await
        .unwrap();
    t.d.report(report(&t.job, "r2", ReportEvent::Stop, 2, Value::Null))
        .await;
    wait_status(&t.d, "SC-1", Status::WaitingInput).await;

    let line = json!({"type": "assistant", "message": {"role": "assistant", "content": [
        {"type": "tool_use", "id": "q1", "name": "AskUserQuestion", "input": {"questions": [
            {"question": "Which store?", "header": "Store", "multiSelect": false,
             "options": [{"label": "SQLite"}, {"label": "Redis"}]}
        ]}}
    ]}});
    std::fs::write(&t.transcript, format!("{line}\n")).unwrap();
    for _ in 0..400 {
        t.d.sup.tick(TickKind::ScreenScan);
        if !job(&t).await.waiting.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(cards(&t, 1).await, ["q1"]);

    let j =
        t.d.action(
            "SC-1",
            UserAction::Approve {
                reason: None,
                expect: Default::default(),
                message: None,
            },
        )
        .await
        .unwrap();
    assert!(
        t.drv
            .calls()
            .contains(&"respawn SC-1 fake-runtime".to_string())
    );
    assert!(j.waiting.is_empty());
    assert_eq!(
        logged(&t.d, &t.job, "question.ended").await,
        [
            json!({"qid": "q1", "tool": "AskUserQuestion", "summary": "Which store?", "how": "session-end"})
        ]
    );
}
