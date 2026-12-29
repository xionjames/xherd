//! Questions from the transcript: a card, answered with keys once the screen shows it (R21, R22).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use xherd_core::chat::{AnsweredFrom, ChatBody, Resolution};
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
    running_waiting(900).await
}

async fn running_waiting(wait_sec: u64) -> T {
    running_config(xherd_core::config::Config {
        permission_wait_sec: wait_sec,
        ..Default::default()
    })
    .await
}

async fn running_config(config: xherd_core::config::Config) -> T {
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

fn append(path: &std::path::Path, text: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn assistant(blocks: Value) -> String {
    format!(
        "{}\n",
        json!({"type": "assistant", "message": {"role": "assistant", "content": blocks}})
    )
}

fn ask(id: &str, questions: Value) -> String {
    assistant(
        json!([{"type": "tool_use", "id": id, "name": "AskUserQuestion",
        "input": {"questions": questions}}]),
    )
}

fn store_question() -> Value {
    json!([{"question": "Which store should the cache use?", "header": "Store",
    "multiSelect": false,
    "options": [
        {"label": "SQLite", "description": "one file"},
        {"label": "Redis", "description": "a server"}
    ]}])
}

fn result(id: &str) -> String {
    format!(
        "{}\n",
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": "User has answered"}
        ]}})
    )
}

async fn job(t: &T) -> Job {
    t.d.action("SC-1", UserAction::Get).await.unwrap()
}

/// Ticks until `n` cards wait (the tick is what reads the transcript).
async fn cards(t: &T, n: usize) -> Vec<String> {
    for _ in 0..400 {
        t.d.sup.tick(TickKind::ScreenScan);
        let j = job(t).await;
        if j.waiting.len() == n {
            return j.waiting.iter().map(|w| w.id.clone()).collect();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never {n} cards");
}

async fn answer(t: &T, qid: &str, option: usize) -> Result<Job, ActionError> {
    answer_all(t, qid, &[&[option]]).await
}

async fn answer_all(t: &T, qid: &str, answers: &[&[usize]]) -> Result<Job, ActionError> {
    t.d.action(
        "SC-1",
        UserAction::Question {
            qid: qid.into(),
            answers: answers.iter().map(|a| a.to_vec()).collect(),
            from: AnsweredFrom::Chat,
        },
    )
    .await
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

fn states(t: &T, qid: &str) -> Vec<Resolution> {
    ChatLog::new(&t.d.paths, &t.job.id)
        .replay(0)
        .into_iter()
        .filter_map(|e| match e.body {
            ChatBody::Question { id, state, .. } if id == qid => Some(state),
            _ => None,
        })
        .collect()
}

async fn states_len(t: &T, qid: &str, n: usize) -> Vec<Resolution> {
    for _ in 0..400 {
        t.d.sup.tick(TickKind::ScreenScan);
        let s = states(t, qid);
        if s.len() >= n {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never {n} states: {:?}", states(t, qid));
}

const SCREEN: &str = "Which store should the cache use?\n1. SQLite\n2. Redis";

#[tokio::test]
async fn a_question_in_the_transcript_becomes_a_card() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    let ids = cards(&t, 1).await;
    assert_eq!(ids, ["q1"]);
    let w = &job(&t).await.waiting[0];
    assert_eq!(w.kind, xherd_core::job::WaitKind::Question);
    assert_eq!(w.summary, "Which store should the cache use?");
    assert!(w.answerable);
    assert_eq!(w.questions[0].options.len(), 2);
    assert_eq!(states(&t, "q1"), vec![Resolution::Waiting]);
}

#[tokio::test]
async fn the_answer_is_typed_only_when_the_screen_shows_the_question() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;

    *t.drv.screen.lock().unwrap() = "working…".into();
    assert_eq!(
        answer(&t, "q1", 1).await.unwrap_err().code,
        "question_not_shown"
    );
    assert_eq!(job(&t).await.waiting.len(), 1);
    assert!(!t.drv.calls().iter().any(|c| c.starts_with("send-keys")));

    assert_eq!(answer(&t, "q1", 7).await.unwrap_err().code, "not_offered");

    *t.drv.screen.lock().unwrap() = SCREEN.into();
    let j = answer(&t, "q1", 1).await.unwrap();
    assert!(j.waiting.is_empty());
    assert!(t.drv.calls().contains(&"send-keys SC-1 2".to_string()));
    assert_eq!(
        answer(&t, "q1", 1).await.unwrap_err().code,
        "already_answered"
    );

    let answered = logged(&t.d, &t.job, "user.question").await;
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0]["summary"], "Which store should the cache use?");
    assert_eq!(answered[0]["tool"], "AskUserQuestion");

    // The tool result ends the card, with the answer and where it came from.
    append(&t.transcript, &result("q1"));
    let s = states_len(&t, "q1", 2).await;
    assert_eq!(
        s[1],
        Resolution::Answered {
            answer: "Redis".into(),
            from: AnsweredFrom::Chat
        }
    );
    // Answered in xherd: no `question.ended` entry.
    assert!(logged(&t.d, &t.job, "question.ended").await.is_empty());
}

#[tokio::test]
async fn a_question_answered_in_the_terminal_leaves_the_card() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    append(&t.transcript, &result("q1"));
    cards(&t, 0).await;
    let s = states_len(&t, "q1", 2).await;
    assert_eq!(s[1], Resolution::InTerminal);
    job(&t).await;
    assert_eq!(
        logged(&t.d, &t.job, "question.asked").await,
        [
            json!({"qid": "q1", "tool": "AskUserQuestion", "summary": "Which store should the cache use?"})
        ]
    );
    assert_eq!(
        logged(&t.d, &t.job, "question.ended").await,
        [
            json!({"qid": "q1", "tool": "AskUserQuestion", "summary": "Which store should the cache use?", "how": "in-terminal"})
        ]
    );
}

fn targets_question() -> Value {
    json!({"question": "Which targets should it build?", "header": "Targets",
    "multiSelect": true,
    "options": [{"label": "Linux"}, {"label": "macOS"}, {"label": "Windows"}]})
}

const STORE_PAGE: &str = "Which store should the cache use?\n❯ 1. SQLite\n  2. Redis";
const TARGETS_PAGE: &str =
    "Which targets should it build?\n❯ 1. [ ] Linux\n  2. [ ] macOS\n  3. [ ] Windows\n  Submit";
const SUBMIT_PAGE: &str = "Targets:  Linux\n❯ 1. Submit answers\n  2. Cancel";

fn keys(t: &T) -> Vec<String> {
    t.drv
        .calls()
        .iter()
        .filter_map(|c| c.strip_prefix("send-keys SC-1 ").map(str::to_string))
        .collect()
}

#[tokio::test]
async fn several_questions_are_answered_page_by_page() {
    let t = running().await;
    let qs = json!([store_question()[0], targets_question()]);
    append(&t.transcript, &ask("q1", qs));
    cards(&t, 1).await;
    assert!(job(&t).await.waiting[0].answerable);
    *t.drv.screen.lock().unwrap() = STORE_PAGE.into();

    // One list per question, and only options it has.
    for bad in [&[&[1][..]][..], &[&[1], &[]], &[&[0, 1], &[0]]] {
        let e = answer_all(&t, "q1", bad).await.unwrap_err();
        assert_eq!(e.code, "not_offered");
    }
    assert!(keys(&t).is_empty());

    t.drv.redraws.lock().unwrap().extend([
        ("2".to_string(), TARGETS_PAGE.to_string()),
        ("Right".to_string(), SUBMIT_PAGE.to_string()),
    ]);
    let j = answer_all(&t, "q1", &[&[1], &[0, 2]]).await.unwrap();
    assert!(j.waiting.is_empty());
    assert_eq!(keys(&t), ["2", "1", "3", "Right", "1"]);

    append(&t.transcript, &result("q1"));
    let s = states_len(&t, "q1", 2).await;
    assert_eq!(
        s[1],
        Resolution::Answered {
            answer: "Store: Redis; Targets: Linux, Windows".into(),
            from: AnsweredFrom::Chat
        }
    );
}

#[tokio::test]
async fn a_page_that_does_not_show_up_leaves_the_card() {
    let t = running().await;
    let qs = json!([store_question()[0], targets_question()]);
    append(&t.transcript, &ask("q1", qs));
    cards(&t, 1).await;
    *t.drv.screen.lock().unwrap() = STORE_PAGE.into();
    // The dialog never redraws: the first answer is typed, nothing more.
    let e = answer_all(&t, "q1", &[&[0], &[0]]).await.unwrap_err();
    assert_eq!(e.code, "question_not_shown");
    assert!(e.message.starts_with("partly answered"), "{}", e.message);
    assert_eq!(keys(&t), ["1"]);
    assert_eq!(job(&t).await.waiting.len(), 1);
}

#[tokio::test]
async fn a_lone_multi_select_is_ticked_and_submitted() {
    let t = running().await;
    append(&t.transcript, &ask("q1", json!([targets_question()])));
    cards(&t, 1).await;

    // A box already ticked, or the cursor moved: the keys would not fit.
    for screen in [
        TARGETS_PAGE.replace("[ ] macOS", "[✔] macOS"),
        TARGETS_PAGE.replace("❯ 1.", "  1.").replace("  2.", "❯ 2."),
    ] {
        *t.drv.screen.lock().unwrap() = screen;
        let e = answer_all(&t, "q1", &[&[0]]).await.unwrap_err();
        assert_eq!(e.code, "question_not_shown");
    }
    assert!(keys(&t).is_empty());

    *t.drv.screen.lock().unwrap() = TARGETS_PAGE.into();
    let j = answer_all(&t, "q1", &[&[1]]).await.unwrap();
    assert!(j.waiting.is_empty());
    assert_eq!(keys(&t), ["2", "Down", "Down", "Down", "Down", "Enter"]);
}

#[tokio::test]
async fn a_question_with_too_many_options_is_not_answerable_here() {
    let t = running().await;
    let mut qs = store_question();
    qs[0]["options"] = json!(vec![json!({"label": "x"}); 9]);
    append(&t.transcript, &ask("q1", qs));
    cards(&t, 1).await;
    assert!(!job(&t).await.waiting[0].answerable);
    assert_eq!(
        answer(&t, "q1", 0).await.unwrap_err().code,
        "question_not_answerable"
    );
}

#[tokio::test]
async fn a_blocked_job_still_takes_the_answer() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    // A permission request blocks the job; the question's dialog may be what
    // blocks the agent, so keys must still go to it.
    let sup = t.d.sup.clone();
    let id = t.job.id.clone();
    let _hook = tokio::spawn(async move {
        sup.permission(
            &id,
            PermRequest {
                tool: "Bash".into(),
                input: json!({"command": "ls"}),
                suggestions: false,
                agent_id: None,
            },
        )
        .await
    });
    cards(&t, 2).await;
    assert_eq!(job(&t).await.status, Status::Blocked);
    *t.drv.screen.lock().unwrap() = SCREEN.into();
    answer(&t, "q1", 0).await.unwrap();
    assert!(t.drv.calls().contains(&"send-keys SC-1 1".to_string()));
}

#[tokio::test]
async fn a_question_card_does_not_outlive_the_job() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    t.d.action(
        "SC-1",
        UserAction::Cancel {
            remove_worktree: false,
        },
    )
    .await
    .unwrap();
    cards(&t, 0).await;
    assert_eq!(
        logged(&t.d, &t.job, "question.ended").await,
        [
            json!({"qid": "q1", "tool": "AskUserQuestion", "summary": "Which store should the cache use?", "how": "session-end"})
        ]
    );
}

#[tokio::test]
async fn a_late_transcript_line_opens_no_card_for_an_ended_job() {
    let t = running().await;
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    t.d.action("SC-1", UserAction::PauseNow).await.unwrap();
    assert!(job(&t).await.waiting.is_empty());
    // Read during the settle period: logged, but no card.
    append(&t.transcript, &ask("q2", store_question()));
    states_len(&t, "q2", 1).await;
    assert!(job(&t).await.waiting.is_empty());
}

#[tokio::test]
async fn a_stopped_job_carries_the_choices_of_its_question() {
    let t = running().await;
    let said = "Which store?\n\nA) SQLite\nB) Memory";
    t.d.report(report(
        &t.job,
        "r2",
        ReportEvent::Stop,
        2,
        json!({"last_assistant_message": said}),
    ))
    .await;
    wait_status(&t.d, "SC-1", Status::WaitingInput).await;
    let c = job(&t).await.choices;
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].question, "Which store?");
    assert_eq!(c[0].options[1].marker, "B)");
    assert_eq!(c[0].options[1].text, "Memory");

    // The next turn clears them.
    t.d.report(report(
        &t.job,
        "r3",
        ReportEvent::UserPromptSubmit,
        3,
        json!({"prompt": "B) Memory"}),
    ))
    .await;
    wait_status(&t.d, "SC-1", Status::Running).await;
    assert!(job(&t).await.choices.is_empty());
}

#[tokio::test]
async fn an_asked_question_carries_its_choices_until_answered() {
    let t = running().await;
    let text = "Which one should I build?\n1. Linux\n2. macOS";
    let call = serde_json::from_value(json!({"id": "c1", "jobId": t.job.id, "cmd": "ask",
        "args": {"text": text}, "at": 1}))
    .unwrap();
    t.d.xap(call).await.unwrap();
    // The agent still runs: nothing to click yet.
    assert!(job(&t).await.choices.is_empty());
    t.d.report(report(&t.job, "r2", ReportEvent::Stop, 2, json!({})))
        .await;
    wait_status(&t.d, "SC-1", Status::WaitingInput).await;
    assert_eq!(job(&t).await.choices[0].options.len(), 2);

    let j =
        t.d.action(
            "SC-1",
            UserAction::Send {
                text: "1. Linux".into(),
            },
        )
        .await
        .unwrap();
    assert!(j.gate.is_none());
    assert!(j.choices.is_empty());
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
async fn a_question_sends_one_waiting_notice() {
    let t = running().await;
    let mut rx = t.d.hub.subscribe();
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    cards(&t, 1).await;
    assert_eq!(
        waiting_notices(&mut rx),
        ["SC-1: asks: Which store should the cache use?"]
    );
}

#[tokio::test]
async fn a_long_question_is_cut_in_the_notice() {
    let t = running().await;
    let mut rx = t.d.hub.subscribe();
    let long = "x".repeat(300);
    append(
        &t.transcript,
        &ask(
            "q1",
            json!([{"question": long, "header": "H", "multiSelect": false,
            "options": [{"label": "A", "description": "a"}, {"label": "B", "description": "b"}]}]),
        ),
    );
    cards(&t, 1).await;
    let said = waiting_notices(&mut rx);
    assert_eq!(said, [format!("SC-1: asks: {}", "x".repeat(120))]);
}

#[tokio::test]
async fn a_muted_waiting_kind_sends_no_question_notice() {
    let t = running_config(muted()).await;
    let mut rx = t.d.hub.subscribe();
    append(&t.transcript, &ask("q1", store_question()));
    cards(&t, 1).await;
    assert!(waiting_notices(&mut rx).is_empty());
}
