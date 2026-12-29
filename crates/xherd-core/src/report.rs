//! Status reports from hooks and `xherd report`, and how they change an agent
//! (spec §5.4, R-008, R-009, R-015, R-016, R-018).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::choices;
use crate::job::{Job, Millis};
use crate::status::{Status, Trigger};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReportEvent {
    // Runtime hooks (`xherd hook <event>`).
    SessionStart,
    UserPromptSubmit,
    PostToolUse,
    Notification,
    Stop,
    // `xherd report --state …` / `--release`.
    Working,
    Idle,
    Blocked,
    Release,
}

impl ReportEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            ReportEvent::SessionStart => "session-start",
            ReportEvent::UserPromptSubmit => "user-prompt-submit",
            ReportEvent::PostToolUse => "post-tool-use",
            ReportEvent::Notification => "notification",
            ReportEvent::Stop => "stop",
            ReportEvent::Working => "working",
            ReportEvent::Idle => "idle",
            ReportEvent::Blocked => "blocked",
            ReportEvent::Release => "release",
        }
    }

    pub fn parse(s: &str) -> Option<ReportEvent> {
        use ReportEvent as E;
        [
            E::SessionStart,
            E::UserPromptSubmit,
            E::PostToolUse,
            E::Notification,
            E::Stop,
            E::Working,
            E::Idle,
            E::Blocked,
            E::Release,
        ]
        .into_iter()
        .find(|e| e.as_str() == s)
    }

    /// Frequent events that are not written to the event log (R-015).
    pub fn is_frequent(self) -> bool {
        matches!(self, ReportEvent::PostToolUse | ReportEvent::Working)
    }
}

/// Wire format of `POST /api/v1/hooks` and of `hook-queue.jsonl` lines (xap.md §8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Client-generated id; replays are de-duplicated by it.
    pub id: String,
    #[serde(alias = "agentId")]
    pub job_id: String,
    pub event: ReportEvent,
    #[serde(default)]
    pub payload: Value,
    pub seq: u64,
    pub at: Millis,
}

/// Who produced a report. Daemon reports (screen rules) have their own sequence
/// and never make a real report stale (R-009).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Job,
    Daemon,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Tell the user (browser, ntfy, …).
    Notify(String),
    /// A prompt-submitted or working report acknowledges a pending delivery (R-022).
    DeliveryAck,
    /// The user typed a prompt that is not a slash command (R-015).
    UserPrompted,
    /// Post-stop work: token usage, auto-approval, PR lookup, parking (R-015).
    AfterStop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Sequence number not greater than the last one: logged, no change (R-009).
    Stale,
    /// The agent has no session xherd considers live: no revival (R-008).
    Dormant,
    Applied {
        from: Status,
        to: Status,
        effects: Vec<Effect>,
    },
}

fn str_field<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| payload.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

/// True when the agent's last message asks the user something, or offers
/// choices to pick from (R-518).
pub fn asks_question(message: &str) -> bool {
    message.trim_end().ends_with('?') || !choices::parse(message).is_empty()
}

/// Background tasks still running at a stop (R-024): Claude Code lists them
/// as `background_tasks` (`[{"status": "running", …}]`) in its `Stop`
/// payload. Such a stop ends a turn, not the work: the task's result starts
/// another turn. Runtimes that send no such list never have any.
pub fn background_running(payload: &Value) -> usize {
    running_tasks(payload).count()
}

/// Whether a running background task could still be asking for permission
/// (R-517): a background shell or monitor never does; a sub-agent, and any
/// type this does not know, may.
pub fn background_may_ask(payload: &Value) -> bool {
    running_tasks(payload).any(|t| {
        !matches!(
            t.get("type").and_then(Value::as_str),
            Some("shell" | "monitor")
        )
    })
}

fn running_tasks(payload: &Value) -> impl Iterator<Item = &Value> {
    payload
        .get("background_tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|t| t.get("status").and_then(Value::as_str) == Some("running"))
}

/// Apply one report to the agent. Pure: the caller persists and runs effects.
pub fn apply_report(agent: &mut Job, r: &Report, origin: Origin, now: Millis) -> Outcome {
    match origin {
        Origin::Job => {
            if r.seq <= agent.last_seq {
                return Outcome::Stale;
            }
            agent.last_seq = r.seq;
        }
        Origin::Daemon => {
            if r.seq <= agent.last_daemon_seq {
                return Outcome::Stale;
            }
            agent.last_daemon_seq = r.seq;
            // Screen rules only report dialogs appearing and disappearing.
            if !matches!(r.event, ReportEvent::Blocked | ReportEvent::Working) {
                return Outcome::Stale;
            }
        }
    }

    if r.event == ReportEvent::Release {
        agent.session = None;
        agent.resume_cmd = None;
    }
    if !agent.status.is_live() {
        return Outcome::Dormant;
    }

    // R-016: session, activity time. Token usage is computed after stop (AfterStop).
    if origin == Origin::Job {
        if let Some(s) = str_field(&r.payload, &["session_id", "session", "sessionId"]) {
            agent.session = Some(s.to_string());
        }
        if let Some(c) = str_field(&r.payload, &["resumeCmd", "resume_cmd"]) {
            agent.resume_cmd = Some(c.to_string());
        }
    }
    agent.last_activity = now;

    let from = agent.status;
    let mut effects = Vec::new();
    use ReportEvent as E;
    match r.event {
        E::SessionStart | E::PostToolUse | E::Working | E::UserPromptSubmit => {
            // A screen rule's "dialog gone" only clears a block it caused itself.
            if origin == Origin::Daemon && !agent.screen_blocked {
                return Outcome::Stale;
            }
            if r.event == E::SessionStart {
                agent.background_tasks = 0;
            }
            // Parallel tools: one allowed tool's PostToolUse must not
            // unblock the others while a permission still waits (R19).
            if !agent.permission_waiting() {
                agent.fire(Trigger::Working, now);
            }
            if r.event == E::UserPromptSubmit {
                effects.push(Effect::DeliveryAck);
                if let Some(p) = str_field(&r.payload, &["prompt"])
                    && !p.trim_start().starts_with('/')
                {
                    effects.push(Effect::UserPrompted);
                }
            } else if r.event == E::Working {
                effects.push(Effect::DeliveryAck);
            }
        }
        // A runtime notification after the agent stopped is an idle reminder
        // ("waiting for your input"), not a block: permission prompts only
        // come mid-turn. Stopped at a gate, the agent stays approvable.
        E::Notification if matches!(agent.status, Status::WaitingInput | Status::Idle) => {}
        E::Notification | E::Blocked => {
            if origin == Origin::Job || agent.status != Status::Blocked {
                let was_blocked = agent.status == Status::Blocked;
                agent.fire(Trigger::Blocked, now);
                if !was_blocked {
                    agent.screen_blocked = origin == Origin::Daemon;
                    let msg = str_field(&r.payload, &["message"]).unwrap_or("needs attention");
                    effects.push(Effect::Notify(format!("{} is blocked: {msg}", agent.name)));
                } else if origin == Origin::Job {
                    agent.screen_blocked = false;
                }
            }
        }
        E::Stop | E::Idle => {
            // An empty message is a turn that said nothing: the earlier one,
            // and its choices, are gone. No message at all keeps it.
            if let Some(m) = ["message", "last_assistant_message"]
                .iter()
                .find_map(|k| r.payload.get(*k).and_then(Value::as_str))
            {
                agent.last_message = Some(m.to_string()).filter(|m| !m.is_empty());
            }
            let question = agent.last_message.as_deref().is_some_and(asks_question);
            let trigger = if agent.gate.is_some() || question {
                Trigger::StoppedAtGate
            } else {
                Trigger::StoppedIdle
            };
            // A background sub-agent's request can outlive the turn: the job
            // stays blocked, so it is not parked or approved past it.
            if !(agent.permission_waiting() && background_may_ask(&r.payload)) {
                agent.fire(trigger, now);
            }
            agent.background_tasks = background_running(&r.payload);
            agent.generation += 1;
            effects.push(Effect::AfterStop);
        }
        E::Release => {}
    }
    Outcome::Applied {
        from,
        to: agent.status,
        effects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn background_tasks_running_at_a_stop() {
        let p = json!({"background_tasks": [
            {"agent_type": "general-purpose", "id": "a1", "status": "running", "type": "subagent"},
            {"command": "sleep 9", "id": "b2", "status": "completed", "type": "shell"},
        ]});
        assert_eq!(background_running(&p), 1);
        assert_eq!(background_running(&json!({"background_tasks": []})), 0);
        assert_eq!(background_running(&json!({})), 0);
        assert_eq!(background_running(&json!({"background_tasks": "odd"})), 0);

        assert!(background_may_ask(&p));
        for (kind, may) in [("shell", false), ("monitor", false), ("workflow", true)] {
            let p = json!({"background_tasks": [{"status": "running", "type": kind}]});
            assert_eq!(background_may_ask(&p), may, "{kind}");
        }
        assert!(background_may_ask(
            &json!({"background_tasks": [{"status": "running"}]})
        ));
    }

    #[test]
    fn a_stop_with_empty_text_drops_the_last_message() {
        let stop = |a: &mut Job, seq, payload| {
            let r = Report {
                id: format!("r{seq}"),
                job_id: a.id.clone(),
                event: ReportEvent::Stop,
                payload,
                seq,
                at: 1,
            };
            apply_report(a, &r, Origin::Job, 1);
            a.fire(Trigger::Working, 1);
        };
        let mut a = running();
        stop(&mut a, 1, json!({"message": "Which one?"}));
        stop(&mut a, 2, json!({}));
        assert_eq!(a.last_message.as_deref(), Some("Which one?"));
        stop(&mut a, 3, json!({"message": ""}));
        assert_eq!(a.last_message, None);
    }

    fn running() -> Job {
        let mut a = Job::new("SC-1", 0);
        a.fire(Trigger::SlotFree, 0);
        a
    }

    fn rep(event: ReportEvent, seq: u64, payload: Value) -> Report {
        Report {
            id: format!("r{seq}"),
            job_id: "x".into(),
            event,
            payload,
            seq,
            at: 0,
        }
    }

    #[test]
    fn wire_format() {
        let r: Report = serde_json::from_value(json!({
            "id": "01J", "agentId": "a1", "event": "user-prompt-submit",
            "payload": {"prompt": "hi"}, "seq": 3, "at": 5
        }))
        .unwrap();
        assert_eq!(r.event, ReportEvent::UserPromptSubmit);
        assert_eq!(r.seq, 3);
    }

    #[test]
    fn background_tasks_are_forgotten_on_a_new_session_or_a_dead_job() {
        let stop = json!({"background_tasks": [{"status": "running"}]});
        let mut a = running();
        apply_report(
            &mut a,
            &rep(ReportEvent::Stop, 1, stop.clone()),
            Origin::Job,
            1,
        );
        assert_eq!(a.background_tasks, 1);
        apply_report(
            &mut a,
            &rep(ReportEvent::SessionStart, 2, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(a.background_tasks, 0);
        apply_report(&mut a, &rep(ReportEvent::Stop, 3, stop), Origin::Job, 3);
        a.fire(Trigger::Pause, 4);
        assert_eq!(a.background_tasks, 0);
    }

    #[test]
    fn stale_reports_do_not_change_state() {
        let mut a = running();
        apply_report(
            &mut a,
            &rep(ReportEvent::Stop, 5, Value::Null),
            Origin::Job,
            1,
        );
        assert_eq!(a.status, Status::Idle);
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::Working, 5, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(out, Outcome::Stale);
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::Working, 4, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(out, Outcome::Stale);
        assert_eq!(a.status, Status::Idle);
    }

    #[test]
    fn daemon_reports_never_make_real_reports_stale() {
        let mut a = running();
        apply_report(
            &mut a,
            &rep(ReportEvent::Blocked, 100, Value::Null),
            Origin::Daemon,
            1,
        );
        assert_eq!(a.status, Status::Blocked);
        assert!(a.screen_blocked);
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::Working, 1, Value::Null),
            Origin::Job,
            2,
        );
        assert!(matches!(
            out,
            Outcome::Applied {
                to: Status::Running,
                ..
            }
        ));
    }

    #[test]
    fn idle_reminder_after_a_stop_does_not_block() {
        let mut a = running();
        a.gate = Some(crate::domain::Gate::Question { text: "?".into() });
        apply_report(
            &mut a,
            &rep(ReportEvent::Stop, 1, Value::Null),
            Origin::Job,
            1,
        );
        assert_eq!(a.status, Status::WaitingInput);
        let idle = json!({"message": "Claude is waiting for your input", "notification_type": "idle_prompt"});
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::Notification, 2, idle),
            Origin::Job,
            2,
        );
        assert_eq!(a.status, Status::WaitingInput);
        assert!(matches!(out, Outcome::Applied { effects, .. } if effects.is_empty()));
        // An explicit report still blocks.
        apply_report(
            &mut a,
            &rep(ReportEvent::Blocked, 3, Value::Null),
            Origin::Job,
            3,
        );
        assert_eq!(a.status, Status::Blocked);
    }

    #[test]
    fn screen_working_does_not_clear_real_block() {
        let mut a = running();
        apply_report(
            &mut a,
            &rep(ReportEvent::Notification, 1, Value::Null),
            Origin::Job,
            1,
        );
        assert_eq!(a.status, Status::Blocked);
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::Working, 1, Value::Null),
            Origin::Daemon,
            2,
        );
        assert_eq!(out, Outcome::Stale);
        assert_eq!(a.status, Status::Blocked);
    }

    #[test]
    fn dormant_agents_are_not_revived() {
        let mut a = running();
        a.fire(Trigger::Pause, 1);
        let out = apply_report(
            &mut a,
            &rep(ReportEvent::SessionStart, 1, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(out, Outcome::Dormant);
        assert_eq!(a.status, Status::Paused);
        assert_eq!(a.last_seq, 1);
    }

    #[test]
    fn stop_with_question_waits_for_input() {
        let mut a = running();
        let out = apply_report(
            &mut a,
            &rep(
                ReportEvent::Stop,
                1,
                json!({"message": "Postgres or SQLite?"}),
            ),
            Origin::Job,
            1,
        );
        assert!(matches!(
            out,
            Outcome::Applied {
                to: Status::WaitingInput,
                ..
            }
        ));
    }

    #[test]
    fn stop_with_a_choice_and_no_question_mark_waits_for_input() {
        let mut a = running();
        let message = "Pick one:\n\nA) SQLite\nB) Memory";
        apply_report(
            &mut a,
            &rep(ReportEvent::Stop, 1, json!({"message": message})),
            Origin::Job,
            1,
        );
        assert_eq!(a.status, Status::WaitingInput);
    }

    #[test]
    fn session_and_resume_cmd_recorded_and_released() {
        let mut a = running();
        apply_report(
            &mut a,
            &rep(
                ReportEvent::SessionStart,
                1,
                json!({"session_id": "s-1", "resumeCmd": "claude -r s-1"}),
            ),
            Origin::Job,
            1,
        );
        assert_eq!(a.session.as_deref(), Some("s-1"));
        assert_eq!(a.resume_cmd.as_deref(), Some("claude -r s-1"));
        apply_report(
            &mut a,
            &rep(ReportEvent::Release, 2, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(a.session, None);
        assert_eq!(a.resume_cmd, None);
    }

    #[test]
    fn slash_commands_are_not_user_prompts() {
        let mut a = running();
        a.fire(Trigger::StoppedIdle, 0);
        let out = apply_report(
            &mut a,
            &rep(
                ReportEvent::UserPromptSubmit,
                1,
                json!({"prompt": "/xherd:next"}),
            ),
            Origin::Job,
            1,
        );
        let Outcome::Applied { effects, .. } = out else {
            panic!()
        };
        assert_eq!(effects, vec![Effect::DeliveryAck]);
    }

    fn permission() -> crate::job::Waiting {
        crate::job::Waiting {
            id: "p1".into(),
            kind: crate::job::WaitKind::Permission,
            since: 0,
            tool: Some("Bash".into()),
            summary: "Bash: ls".into(),
            options: vec![crate::chat::PermOption::Allow],
            questions: vec![],
            answerable: true,
        }
    }

    #[test]
    fn a_waiting_permission_keeps_the_job_blocked() {
        let mut a = running();
        a.fire(Trigger::Blocked, 0);
        a.waiting.push(permission());
        for (i, ev) in [
            ReportEvent::PostToolUse,
            ReportEvent::SessionStart,
            ReportEvent::UserPromptSubmit,
        ]
        .into_iter()
        .enumerate()
        {
            apply_report(&mut a, &rep(ev, i as u64 + 1, Value::Null), Origin::Job, 1);
            assert_eq!(a.status, Status::Blocked);
        }
        a.waiting.clear();
        apply_report(
            &mut a,
            &rep(ReportEvent::PostToolUse, 9, Value::Null),
            Origin::Job,
            2,
        );
        assert_eq!(a.status, Status::Running);
    }

    #[test]
    fn a_stop_with_a_background_task_keeps_a_waiting_permission_blocked() {
        let busy = json!({"background_tasks": [{"status": "running"}]});
        for event in [ReportEvent::Stop, ReportEvent::Idle] {
            let mut a = running();
            a.fire(Trigger::Blocked, 0);
            a.waiting.push(permission());
            apply_report(&mut a, &rep(event, 1, busy.clone()), Origin::Job, 1);
            assert_eq!(a.status, Status::Blocked);
            assert_eq!(a.background_tasks, 1);
            apply_report(&mut a, &rep(event, 2, json!({})), Origin::Job, 2);
            assert_eq!(a.status, Status::Idle);
        }
    }

    fn any_event() -> impl Strategy<Value = ReportEvent> {
        prop_oneof![
            Just(ReportEvent::SessionStart),
            Just(ReportEvent::UserPromptSubmit),
            Just(ReportEvent::PostToolUse),
            Just(ReportEvent::Notification),
            Just(ReportEvent::Stop),
            Just(ReportEvent::Working),
            Just(ReportEvent::Idle),
            Just(ReportEvent::Blocked),
            Just(ReportEvent::Release),
        ]
    }

    proptest! {
        /// Reports alone never take a live agent out of the live set, never move
        /// a dormant one, and sequence numbers only grow.
        #[test]
        fn reports_keep_invariants(
            start_live in any::<bool>(),
            steps in prop::collection::vec(
                (any_event(), 0u64..50, any::<bool>(), any::<bool>()),
                0..60,
            ),
        ) {
            let mut a = running();
            if !start_live { a.fire(Trigger::Pause, 0); }
            let initial = a.status;
            let mut waits = false;
            for (i, (ev, seq, daemon, busy)) in steps.into_iter().enumerate() {
                let before = (a.last_seq, a.last_daemon_seq);
                let origin = if daemon { Origin::Daemon } else { Origin::Job };
                // A permission request blocks the job, as the actor does.
                if i == 3 && start_live {
                    a.fire(Trigger::Blocked, 0);
                    a.waiting.push(permission());
                    waits = true;
                }
                let payload = if busy {
                    json!({"background_tasks": [{"status": "running"}]})
                } else {
                    Value::Null
                };
                apply_report(&mut a, &rep(ev, seq, payload), origin, i as i64);
                prop_assert!(a.last_seq >= before.0 && a.last_daemon_seq >= before.1);
                if start_live {
                    prop_assert!(a.status.is_live());
                } else {
                    prop_assert_eq!(a.status, initial);
                }
                if a.status != Status::Blocked { prop_assert!(!a.screen_blocked); }
                // Reports alone never unblock a job while a permission waits.
                if waits && !busy && matches!(ev, ReportEvent::Stop | ReportEvent::Idle) {
                    // A last stop ends the work: the actor resolves what waited.
                    a.waiting.clear();
                    waits = false;
                }
                if waits {
                    prop_assert_eq!(a.status, Status::Blocked);
                }
            }
        }
    }
}
