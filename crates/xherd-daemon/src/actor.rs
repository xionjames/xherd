//! One actor per agent (design §3.2). The actor owns the `Job` value, applies
//! messages one at a time with the pure functions of `xherd-core`, persists,
//! and publishes. Slow work runs in spawned tasks and comes back as `WorkDone`
//! tagged with the agent's generation; stale results are dropped.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use xherd_core::chat::{AnsweredFrom, PermOption};
use xherd_core::config::Config;
use xherd_core::domain::{Commit, CommitStatus, Gate, TaskStatus};
use xherd_core::job::{Setup, SetupState};
use xherd_core::report::{Effect, Origin, Outcome, Report, ReportEvent, apply_report};
use xherd_core::status::next_status;
use xherd_core::xap::{Refusal, XapCall, XapCmd, refuse as refusal};
use xherd_core::{Job, Status, Trigger};
use xherd_flow::Pack;
use xherd_flow::xap::{CommitFact, DocFact, DocState, Observed, VerifyFact};
use xherd_store::{Event, Store};
use xherd_term::ScreenRules;

use crate::driver::{Driver, JobCtx};
use crate::setup;
use crate::support::{
    Change, Clock, Hub, SCOPE_CREDENTIAL, SCOPE_HOOKS, SCOPE_XAP, TOKEN_AGENT, TOKEN_JOB,
    mint_token,
};

#[derive(Debug)]
pub enum Msg {
    Report(Report, Origin, Option<oneshot::Sender<ReportResult>>),
    User(UserAction, oneshot::Sender<Result<Job, ActionError>>),
    Xap(XapCall, oneshot::Sender<Result<Value, Refusal>>),
    /// A `triage.pick` call with what the daemon resolved for the picked flow
    /// (`None` when it could not: the user then decides, R9).
    Pick(
        XapCall,
        Option<FlowPlan>,
        oneshot::Sender<Result<Value, Refusal>>,
    ),
    Tick(TickKind),
    /// A tool's permission request from the runtime's hook (R19): the answer
    /// goes back on the channel, `None` when xherd does not decide (the
    /// runtime then asks in its own prompt).
    Permission(PermRequest, oneshot::Sender<Option<PermOption>>),
    /// The user reads a waiting request's whole input (R10).
    PermissionInput(String, oneshot::Sender<Result<Value, ActionError>>),
    /// What the ACP driver got from the agent for the chat (R6): ignored for
    /// a job that is not an ACP job.
    Acp(AcpEvent),
    /// At the daemon's start: the terminal sessions that are not any job's
    /// own, so the job can kill the action sessions it does not know (R12).
    Sessions(Arc<Vec<String>>),
    WorkDone {
        generation: u64,
        result: WorkResult,
    },
    /// Before the job is deleted (S1): refused unless it ended and its
    /// worktree is gone; on `Ok` the actor has revoked its tokens and stops,
    /// so it never saves the job again.
    Retire(oneshot::Sender<Result<(), ActionError>>),
    /// After a `RemoveWorktree`: answered once its teardown and the removal
    /// have ended (#362, R5), at once when none runs.
    Removal(oneshot::Sender<Result<(), ActionError>>),
}

/// What an ACP session tells the chat.
#[derive(Debug, Clone, PartialEq)]
pub enum AcpEvent {
    /// One `session/update`'s `update` object, as JSON text.
    Update(String),
    /// A prompt ended: the held agent message is complete.
    PromptEnd,
}

/// What a job needs to move to another flow, resolved by the daemon (it needs
/// the store): the stages' agents, the fresh-context checks and the agents the
/// job does not hold yet.
#[derive(Debug, Clone)]
pub struct FlowPlan {
    pub stage_agents: BTreeMap<String, xherd_core::agent_def::StageAgent>,
    pub fresh_checks: BTreeSet<String>,
    pub agents: BTreeMap<String, xherd_core::agent_def::JobAgent>,
}

/// A flow the agent picked that waits for its stop to be applied (R5).
#[derive(Debug)]
struct PendingSwitch {
    pack: String,
    flow: String,
    reason: String,
    plan: FlowPlan,
}

/// What the runtime's permission hook sends (R19).
#[derive(Debug, Clone, PartialEq)]
pub struct PermRequest {
    pub tool: String,
    pub input: Value,
    /// The request carries `permission_suggestions`, so `allow-always` can be offered.
    pub suggestions: bool,
    /// The sub-agent that asks; `None` for the main session.
    pub agent_id: Option<String>,
}

/// A permission request whose hook waits. Memory only: the call is compared
/// with the runtime's tool reports.
struct PendingPermission {
    reply: oneshot::Sender<Option<PermOption>>,
    tool: String,
    input: Value,
    agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserAction {
    /// Supervisor only: a slot is free.
    Start {
        port_base: u16,
    },
    Pause,
    /// The kill switch (R-032): pause now, with no handoff note and ending a
    /// pause that still waits for one.
    PauseNow,
    Resume,
    /// Drop a limit wait (#280 R6): the job stays paused until the user
    /// resumes it.
    CancelLimitWait,
    /// `remove_worktree`: once cancelled, also remove the worktree (R12).
    Cancel {
        remove_worktree: bool,
    },
    /// Remove a `done` or `cancelled` agent's worktree (R13, R14), after the
    /// profile's teardown commands unless the user skips them (#362, R5).
    RemoveWorktree {
        skip_teardown: bool,
    },
    Send {
        text: String,
    },
    /// Resume a session-less agent with a question (#121, R5–R7): the
    /// session is held open until the agent does flow work or the user
    /// finishes it.
    Ask {
        text: String,
    },
    /// End an Ask session (R9): back to `watching`, else `paused`.
    Finish,
    /// Approve the open gate and hand on the next command (R-104).
    Approve {
        reason: Option<String>,
        /// Document → hash the user read (UI): refused when the file changed
        /// since, so the approval covers exactly what was shown.
        expect: std::collections::BTreeMap<String, String>,
        /// Commit gate: the commit message as the user edited it (else the
        /// agent's proposal is used).
        message: Option<String>,
    },
    /// Send the agent a change request for the open gate (R-105).
    RequestChanges {
        comment: String,
    },
    /// Change what xherd may approve by itself (R-109).
    SetAutonomy {
        level: xherd_core::autonomy::Autonomy,
    },
    /// Change the tool-permission mode (R-002a) with the runtime's argv for
    /// it, built by `Daemon::set_permission_mode`; used from the next start.
    SetMode {
        mode: xherd_core::permission::PermissionMode,
        launch: Vec<String>,
    },
    /// Change the model (issue #112), with the launch argv rebuilt by
    /// `Daemon::set_model`; used from the next start.
    SetModel {
        model: Option<String>,
        launch: Vec<String>,
    },
    /// Shared memory (spec §16.6): commit the proposed `AGENTS.md` (`text` =
    /// the user's edit, else the agent's file) on the agent's branch.
    MemoryAccept {
        text: Option<String>,
    },
    MemoryDismiss,
    /// Commit the user's own edits (#296, R3): exactly `files`, with `subject`
    /// as the whole message. `accept`: the user has seen the warnings (R5).
    CommitChanges {
        files: Vec<String>,
        subject: String,
        accept: bool,
    },
    /// Drop the pending agent-memory proposal (R29): after an accept, which
    /// `Daemon::agent_memory_accept` wrote, or a dismiss. Memory is untouched.
    AgentMemoryClear,
    /// End a job without a workflow by hand (R30): it has no PR to merge.
    MarkDone,
    /// The job now belongs to this saved agent (R32): accepting a
    /// suggestion or "Save as agent". Only `Job.agent` changes, to the
    /// agent's version 1 snapshot; the job keeps its own settings.
    AttachAgent {
        snapshot: Box<xherd_core::agent_def::JobAgent>,
    },
    /// Remember that the user does not want this job's suggestion (R32).
    SuggestionDismiss,
    /// Check the agent's pull request now (issue #131): the automatic poll
    /// without its guards, refused `no_pr` without a PR URL.
    CheckPr,
    /// Merge the PR's base into its branch (#139, R14): a new session with
    /// the pack's `conflicts` command.
    ResolveConflicts,
    /// Fix the failing checks of the PR (R5): a new session with the pack's
    /// `ci-fix` command. `Daemon::fix_checks` wrote `ci-failures.json` first.
    FixChecks,
    /// A job that stopped without a remote has one now (R9): a new session
    /// with the ship command. `Daemon::set_origin` added and pushed it first.
    ShipAgain,
    /// Promote the job to `flow` (#365, R6-R7): `Daemon::promote` resolved
    /// that flow's agents and fresh checks first (they need the store); the
    /// actor re-checks the job and applies them.
    Promote {
        flow: String,
        stage_agents: BTreeMap<String, xherd_core::agent_def::StageAgent>,
        fresh_checks: BTreeSet<String>,
        agents: BTreeMap<String, xherd_core::agent_def::JobAgent>,
    },
    /// The user picks the flow of an `auto` job (R6, R10): either answering
    /// the agent's question or confirming/changing its `FlowPick` gate.
    /// `Daemon::pick_flow` resolved the flow's agents and checks first.
    SwitchFlow {
        pack: String,
        flow: String,
        stage_agents: BTreeMap<String, xherd_core::agent_def::StageAgent>,
        fresh_checks: BTreeSet<String>,
        agents: BTreeMap<String, xherd_core::agent_def::JobAgent>,
    },
    /// End a job that stopped without a remote (R10). `Daemon::finish_local`
    /// merged its branch into the base checkout first.
    FinishLocal,
    /// The branch was pushed to `origin` (R5): log `user.push` with the sha
    /// that went out and check the push status again. `Daemon::push` ran git
    /// first.
    Pushed {
        head: String,
    },
    /// Run an action of the job (R9, R14): `approve` is the user's allowance
    /// of its exact command; `port_base` is filled in by the supervisor.
    ActionRun {
        id: String,
        approve: bool,
        port_base: Option<u16>,
    },
    /// Stop a running action: Ctrl-C, then a kill after `STOP_GRACE` (R11).
    ActionStop {
        id: String,
    },
    /// Stop it, then run it again; `approve` as for `ActionRun` (R11).
    ActionRestart {
        id: String,
        approve: bool,
    },
    /// Remove an action of the job; a running one is stopped first (R17).
    ActionRemove {
        id: String,
    },
    /// The user allowed the command whose hash this is, by saving it to the
    /// repo profile `profile` (R22); refused `action_changed` when the
    /// action's command moved on since.
    ActionApprove {
        id: String,
        hash: String,
        profile: String,
    },
    /// Hide the "Save actions to repo profile" card for this job (R23).
    ActionsCardDismiss,
    /// Answer a waiting permission card (R20).
    Permission {
        pid: String,
        answer: PermOption,
        from: AnsweredFrom,
    },
    /// Answer a waiting question card: the 0-based options picked for each of
    /// its questions (R22).
    Question {
        qid: String,
        answers: Vec<Vec<usize>>,
        from: AnsweredFrom,
    },
    Get,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickKind {
    ScreenScan,
    IdleCheck,
    ParkCheck,
    /// `maxSessionMinutes` (R-1206).
    SessionLimit,
    /// `recover`: the daemon just started, so a missing session means the
    /// terminal server went away with a container restart, not that the
    /// agent died; the agent is parked or resumed instead of failed.
    SessionCheck {
        alive: bool,
        recover: bool,
    },
    /// TODO checks and PR polling arrive with those features (v1.x / M4).
    TodoTick,
    PrPoll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkResult {
    Screen(String),
    DeliveryTimeout {
        delivery: u64,
    },
    /// The host plugin's answer to `pr-for-branch` (R-302).
    PrLookup(Result<Option<String>, String>),
    /// The host's answer to a poll of the pull request (R-303).
    /// The host's answer to `pr-template` (R-153).
    PrTemplates(Result<Vec<xherd_plugin::host::Template>, String>),
    /// `None` comments: they could not be read (the status still counts).
    PrPoll(
        Result<
            (
                xherd_core::pr::Snapshot,
                Option<Vec<xherd_core::pr::Comment>>,
            ),
            String,
        >,
    ),
    /// Tokens of a runtime session, read from its transcript (R-1205).
    Usage {
        session: String,
        tokens: u64,
    },
    /// Every sha on the branch since the base, and the commits among them
    /// no recorded commit matched, oldest first, with their files (R4).
    /// `unpushed` are the shas missing on the local `origin/<branch>` ref
    /// (`None`: no such ref); `push_known` is false when git failed reading
    /// it, so the rows keep their status. `seq` orders overlapping checks.
    BranchCommits {
        on_branch: Vec<String>,
        found: Vec<xherd_core::domain::BranchCommit>,
        seq: u64,
        unpushed: Option<Vec<String>>,
        push_known: bool,
    },
    /// A range of the session's transcript (R4): the file found (kept for the
    /// next reads), the offset it was read from, and what came back (`None`:
    /// no file yet) with the file's length.
    ChatRead {
        session: String,
        file: Option<PathBuf>,
        offset: u64,
        read: Option<(Vec<u8>, u64)>,
    },
    /// A permission request waited as long as `permissionWaitSec` (R19).
    PermissionTimeout {
        pid: String,
    },
    /// The pane of a running action is dead: its exit status (`None` when a
    /// signal killed it) and what it printed (R11, R13).
    /// `stopped`: the user (or the job's end) stopped it; `restart` carries
    /// the approval flag of a Restart, which runs it again.
    ActionEnded {
        id: String,
        exit: Option<i32>,
        output: String,
        stopped: bool,
        restart: Option<bool>,
    },
    /// The action's pane still runs (a service counts as succeeded, R23).
    ActionAlive {
        id: String,
    },
    /// The action's session is gone with no exit status.
    ActionGone {
        id: String,
    },
    /// A setup step ended (#340): its warnings, or why it failed. `run`
    /// tells which step: a result of an earlier one is dropped.
    Setup {
        run: u64,
        result: Result<Vec<String>, setup::Failure>,
    },
    /// A teardown step ended (#362), checked against `teardown_run`.
    Teardown {
        run: u64,
        result: Result<Vec<String>, setup::Failure>,
    },
}

impl WorkResult {
    /// Results that stay valid when the agent's generation moved on: results
    /// about actions (hand-on, resume), since an action outlives the session,
    /// the branch check (R4), which the stop that starts it often ends, the
    /// transcript read (R4): its offset is checked against the follower, not
    /// the generation, and a setup or teardown step, checked against its own
    /// run counter.
    fn outlives_generation(&self) -> bool {
        matches!(
            self,
            WorkResult::ActionEnded { .. }
                | WorkResult::ActionAlive { .. }
                | WorkResult::ActionGone { .. }
                | WorkResult::BranchCommits { .. }
                | WorkResult::ChatRead { .. }
                | WorkResult::PermissionTimeout { .. }
                | WorkResult::Setup { .. }
                | WorkResult::Teardown { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReportResult {
    Applied,
    Stale,
    Dormant,
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct ActionError {
    pub code: &'static str,
    pub message: String,
}

/// Lines of scrollback an action's pane keeps for its log (R13).
const ACTION_HISTORY_LINES: u32 = 20_000;
/// What the flow chosen by triage starts with (R4).
fn triage_note(reason: &str) -> String {
    format!(
        "Triage chose this flow because: {reason}. .xherd/spec/ticket.md holds what was asked and memory.md what triage found; nothing is committed yet."
    )
}

/// The start command's prompt for a job promoted from the `from` flow (R7).
fn promote_note(from: &str) -> String {
    let (read, stale) = if from == xherd_core::new::FLOW_PLAN {
        (
            " .xherd/spec/plan.md holds the plan so far: read it.",
            ".xherd/spec/pr.md and .xherd/spec/review.md if there are any",
        )
    } else {
        ("", ".xherd/spec/pr.md if there is one")
    };
    format!(
        "This job was promoted from the {from} flow: .xherd/spec/ticket.md holds what was asked, the commits on the branch are already made and memory.md says what was done.{read} Run git status: uncommitted changes left by a dropped proposal belong in the tasks' files. Delete the stale {stale}."
    )
}

/// The refusal for a promotion `promote_targets` does not list (#365, R6).
pub(crate) fn not_promotable(job: &str, flow: &str) -> String {
    format!(
        "{job} cannot be promoted to {flow}: a quick job can be promoted to plan or feature, a plan job to feature"
    )
}

/// How long Stop waits after Ctrl-C before killing the session (R11).
const STOP_GRACE: Duration = Duration::from_secs(5);

/// R3: an action's folder, once symlinks are followed, stays inside the
/// worktree. A folder that does not exist yet is judged by its nearest
/// existing parent (the lexical check already ran).
fn cwd_inside(wd: &Path, cwd: &str) -> Result<(), Refusal> {
    let root = wd
        .canonicalize()
        .map_err(|e| refusal("no_workspace", format!("worktree: {e}")))?;
    let mut p = wd.join(cwd);
    let real = loop {
        match p.canonicalize() {
            Ok(r) => break r,
            Err(_) if p.pop() => {}
            Err(_) => return Ok(()),
        }
    };
    if real.starts_with(&root) {
        Ok(())
    } else {
        Err(refusal(
            "path_outside_workspace",
            "cwd leaves the worktree through a link",
        ))
    }
}

/// Ctrl-C an action's session, wait up to `STOP_GRACE` for its pane to die,
/// and take what it printed: its exit status (`None` when killed by a signal
/// or still alive) and its output. The caller ends the session (R11).
async fn stop_action_session(driver: &dyn Driver, session: &str) -> (Option<i32>, String) {
    if let Err(e) = driver.interrupt_session(session).await {
        tracing::warn!(%session, "{}", e);
    }
    let deadline = std::time::Instant::now() + STOP_GRACE;
    let mut exit = None;
    loop {
        match driver.action_status(session).await {
            Ok(Some(st)) if st.dead => {
                exit = st.exit;
                break;
            }
            Ok(None) => break,
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let output = driver
        .action_history(session, crate::actions::MAX_LOG_BYTES)
        .await
        .unwrap_or_default();
    (exit, output)
}

/// A job that shipped without a remote and now waits for the user (R9, R10).
pub(crate) fn stopped_without_origin(job: &Job) -> bool {
    job.no_origin && job.gate.is_none() && matches!(job.status, Status::Idle | Status::Paused)
}

/// The sidecar that records which `permissions.allow` entries xherd wrote
/// (R3), so the next rewrite removes those and keeps the user's own.
const MCP_ALLOW_SIDECAR: &str = ".xherd/mcp-allow.json";

/// Make the runtime's settings file allow exactly `target` (plus what the
/// user wrote): the entries recorded in the sidecar are replaced. A name the
/// file already allowed is not recorded, so it is not removed later.
async fn write_mcp_allow(
    wd: &Path,
    h: &xherd_plugin::runtime::HookFile,
    rule: &str,
    target: &[String],
) -> Result<(), String> {
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    let side = wd.join(MCP_ALLOW_SIDECAR);
    let before: Vec<String> = xherd_core::runner::read_file(&side)
        .await
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let f = wd.join(&h.file);
    let existing = xherd_core::runner::read_file(&f)
        .await
        .map_err(|e| format!("{}: {e}", f.display()))?
        .map(text);
    if existing.is_none() && target.is_empty() {
        return Ok(());
    }
    let new = xherd_plugin::runtime::set_mcp_allow(existing.as_deref(), h, rule, &before, target)?;
    let rule_of = |n: &String| rule.replace("{name}", n);
    let user_rules: Vec<String> = existing
        .as_deref()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .and_then(|v| v.pointer("/permissions/allow")?.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| r.as_str().map(str::to_string))
        .filter(|r| !before.iter().any(|n| &rule_of(n) == r))
        .collect();
    let owned: Vec<String> = target
        .iter()
        .filter(|n| !user_rules.contains(&rule_of(n)))
        .cloned()
        .collect();
    if existing.as_deref() != Some(new.as_str()) {
        xherd_core::runner::write_file(&f, new.as_bytes(), None)
            .await
            .map_err(|e| format!("{}: {e}", f.display()))?;
    }
    if owned != before {
        let json = serde_json::to_vec_pretty(&owned).expect("json");
        xherd_core::runner::write_file(&side, &json, None)
            .await
            .map_err(|e| format!("{}: {e}", side.display()))?;
    }
    Ok(())
}

fn refuse(code: &'static str, message: impl Into<String>) -> ActionError {
    ActionError {
        code,
        message: message.into(),
    }
}

/// Sent by actors to the supervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupEvent {
    StatusChanged {
        id: String,
        to: Status,
    },
    /// The job's current agent changed (D26, R40): the supervisor counts
    /// its live jobs against the new one from now on.
    AgentChanged {
        id: String,
        agent: Option<String>,
    },
    /// Whether an action of the job runs: the supervisor keeps the job's
    /// port block while one does (R12a).
    ActionsRunning {
        id: String,
        running: bool,
    },
    /// The job's actor retired (S1): the supervisor forgets the job.
    Retired {
        id: String,
    },
}

/// The settings actors read, replaced as a whole when the config is saved
/// (`Daemon::save_config`), so most settings apply without a restart.
#[derive(Clone)]
pub struct SettingsHandle(Arc<std::sync::RwLock<Arc<ActorSettings>>>);

impl SettingsHandle {
    pub fn new(s: ActorSettings) -> SettingsHandle {
        SettingsHandle(Arc::new(std::sync::RwLock::new(Arc::new(s))))
    }
    pub fn get(&self) -> Arc<ActorSettings> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set(&self, s: ActorSettings) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(s);
    }
}

/// Settings an actor reads (snapshot of config).
#[derive(Debug, Clone)]
pub struct ActorSettings {
    /// Git hosts with their providers (`gitHosts`): which host plugin serves a remote.
    pub git_hosts: Vec<xherd_core::config::GitHost>,
    pub idle_alert_minutes: u64,
    pub gate_park_minutes: u64,
    pub fresh_sessions: bool,
    /// Longest a pause waits for the handoff note (`pauseTimeoutSec`, R-026).
    pub pause_timeout: Duration,
    pub delivery_ack: Duration,
    pub xherd_bin: String,
    pub xherd_url: String,
    pub screen_rules: Option<ScreenRules>,
    /// Install missing toolchain versions before the runtime starts
    /// (container); native installs only resolve (R-653).
    pub toolchain_install: bool,
    /// Default versions for tools without a version file (`toolchainDefaults`).
    pub toolchain_defaults: std::collections::BTreeMap<String, String>,
    /// Longest a task's `verify:` command may run.
    pub verify_timeout: Duration,
    /// Time between polls of a watched PR (R-303); zero = never.
    pub pr_poll: Duration,
    /// Code tripwires (R-115), from the config at daemon start.
    pub max_session_minutes: u64,
    pub max_review_loops: u32,
    /// Consecutive automatic approvals allowed (R-120); 0 = no limit.
    pub max_auto_approvals_in_row: u32,
    pub job_token_budget: u64,
    pub daily_token_budget: u64,
    pub max_diff_lines: usize,
    pub sensitive_paths: Vec<String>,
    /// Plugins switched off (`disabledPlugins`): the host, the trust writer
    /// and the toolchain plugins skip them while running.
    pub disabled_plugins: Vec<String>,
    /// Notification kinds that are not published (`mutedNotifications`).
    /// Offer to save a job's setup as an agent (`suggestAgents`, R30).
    pub suggest_agents: bool,
    pub muted_notifications: Vec<String>,
    /// Job actions are on (`jobActions`, R6) and how many a job holds
    /// (`maxActionsPerJob`).
    pub job_actions: bool,
    pub max_actions_per_job: usize,
    /// Longest a permission request waits for an answer (`permissionWaitSec`,
    /// R19); zero means no limit.
    pub permission_wait: Duration,
    /// Host names a local proxy serves xherd under (`trustedHosts`, #230);
    /// only values `normalize_host` accepts.
    pub trusted_hosts: Vec<String>,
    /// Runtimes that switch to their fallback at a usage limit
    /// (`limitFallback`, #280) and the wait without a reset time
    /// (`limitRetryMinutes`).
    pub limit_fallback: std::collections::BTreeMap<String, bool>,
    pub limit_retry_minutes: u64,
}

impl ActorSettings {
    /// The config-derived fields over `base` (the parts that do not come
    /// from the config: binary, URL, runtime options). Called at start and
    /// whenever the config is saved, so these settings are live.
    pub fn from_config(
        c: &Config,
        base: ActorSettings,
        pr_poll_override: Option<Duration>,
    ) -> ActorSettings {
        ActorSettings {
            idle_alert_minutes: c.idle_alert_minutes,
            gate_park_minutes: c.gate_park_minutes,
            fresh_sessions: c.fresh_sessions,
            pause_timeout: Duration::from_secs(c.pause_timeout_sec),
            toolchain_defaults: c.toolchain_defaults.clone(),
            pr_poll: pr_poll_override.unwrap_or(Duration::from_secs(c.pr_poll_minutes * 60)),
            max_session_minutes: c.max_session_minutes,
            max_review_loops: c.max_review_loops,
            max_auto_approvals_in_row: c.max_auto_approvals_in_row,
            job_token_budget: c.job_token_budget,
            daily_token_budget: c.daily_token_budget,
            max_diff_lines: c.max_diff_lines,
            sensitive_paths: c.sensitive_paths.clone(),
            disabled_plugins: c.disabled_plugins.clone(),
            git_hosts: c.git_hosts.clone(),
            muted_notifications: c.muted_notifications.clone(),
            suggest_agents: c.suggest_agents,
            job_actions: c.job_actions,
            max_actions_per_job: c.max_actions_per_job,
            permission_wait: Duration::from_secs(c.permission_wait_sec),
            limit_fallback: c.limit_fallback.clone(),
            limit_retry_minutes: c.limit_retry_minutes,
            trusted_hosts: c
                .trusted_hosts
                .iter()
                .filter_map(|h| xherd_core::config::normalize_host(h).ok())
                .collect(),
            ..base
        }
    }
}

/// `host` with its secrets as they are on disk now, and, when it declares a
/// `token` secret but has none of its own, the one kept for `remote_host` in
/// Settings → Git access (read on each use, so a new token applies at once).
///
/// The plugin's own token is kept only for a host the user named: one with a
/// row in Settings → Git access (`git_hosts`) or a plain, wildcard-free name in
/// the plugin's `data.git.hosts`. The remote host comes from the agent's PR URL
/// or its `origin`, both of which the agent can change; a pattern such as
/// `*gitlab*` would otherwise hand the token to `gitlab.attacker.io`.
pub(crate) fn with_git_token(
    host: Arc<xherd_plugin::host::Host>,
    remote_host: Option<&str>,
    git_hosts: &[xherd_core::config::GitHost],
    secrets: &std::path::Path,
) -> Arc<xherd_plugin::host::Host> {
    let Ok(all) = xherd_core::config::Secrets::load(secrets) else {
        return host;
    };
    let mut h = (*host).clone();
    // The plugin's own secrets as they are now (saved in the UI, no restart).
    h.ctx.secrets =
        xherd_plugin::resolve_secrets(&h.plugin.manifest, &all.for_plugin(h.plugin.name()));
    let named = remote_host.is_some_and(|r| {
        git_hosts.iter().any(|g| g.host.eq_ignore_ascii_case(r))
            || xherd_plugin::git::Git::of(&h.plugin.manifest)
                .ok()
                .flatten()
                .is_some_and(|g| {
                    g.hosts
                        .iter()
                        .any(|p| !p.contains('*') && p.eq_ignore_ascii_case(r))
                })
    });
    if !named {
        h.ctx.secrets.remove("token");
    }
    let own = h
        .ctx
        .secrets
        .get("token")
        .is_some_and(|t| t.as_str().is_some_and(|t| !t.is_empty()));
    // Only a plugin that asks for a `token` gets the host's one: it is never
    // handed to a plugin that did not declare it.
    let declares = h
        .plugin
        .manifest
        .settings
        .iter()
        .any(|s| s.secret && s.key == "token");
    if declares
        && !own
        && let Some(t) = remote_host.and_then(|r| all.git_token(r))
    {
        h.ctx.secrets.insert("token".into(), t.into());
    }
    Arc::new(h)
}

/// The daemon's offset from UTC in seconds, from `date +%z` (`+0530`); 0 when
/// it cannot be read. Clock times in a limit banner are local (#280).
async fn local_utc_offset_secs() -> i64 {
    let out = xherd_core::exec::run(
        xherd_core::exec::Cmd::new(["date", "+%z"]).timeout(Duration::from_secs(5)),
    )
    .await;
    out.ok()
        .and_then(|o| parse_utc_offset(o.stdout_str().trim()))
        .unwrap_or(0)
}

fn parse_utc_offset(z: &str) -> Option<i64> {
    let (sign, digits) = match z.as_bytes().first()? {
        b'+' => (1, &z[1..]),
        b'-' => (-1, &z[1..]),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (
        digits[..2].parse::<i64>().ok()?,
        digits[2..].parse::<i64>().ok()?,
    );
    Some(sign * (h * 3600 + m * 60))
}

/// The host name of the worktree's `origin` remote.
pub(crate) async fn origin_host(wd: &std::path::Path) -> Option<String> {
    let out = xherd_core::exec::run(
        xherd_core::exec::Cmd::new([
            "git",
            "-C",
            &wd.display().to_string(),
            "config",
            "--get",
            "remote.origin.url",
        ])
        .as_agent(),
    )
    .await
    .ok()?;
    crate::git_access::remote_host(String::from_utf8_lossy(&out.stdout).trim())
}

/// Which host plugin serves a remote on `remote_host` (D24): the provider
/// named on its row in Settings → Git access, else the plugin whose patterns
/// claim the name, else `github` (what every remote used before providers).
/// A switched-off plugin is never chosen, and none stands in for it: `None`.
pub fn pick_host(
    hosts: &[Arc<xherd_plugin::host::Host>],
    git_hosts: &[xherd_core::config::GitHost],
    disabled: &[String],
    remote_host: Option<&str>,
) -> Option<Arc<xherd_plugin::host::Host>> {
    let on = |h: &Arc<xherd_plugin::host::Host>| !disabled.iter().any(|n| n == h.plugin.name());
    let named = |n: &str| hosts.iter().find(|h| h.plugin.name() == n);
    let by_row = remote_host.and_then(|r| {
        git_hosts
            .iter()
            .find(|g| g.host == r)
            .and_then(|g| g.provider.as_deref())
    });
    let claimed = || {
        let r = remote_host?;
        hosts.iter().find(|h| {
            xherd_plugin::git::Git::of(&h.plugin.manifest)
                .ok()
                .flatten()
                .is_some_and(|g| g.claims(r))
        })
    };
    // The remote's own provider, even when it is switched off: another
    // plugin (`gh` on a GitLab merge request) would only fail on every poll.
    by_row
        .and_then(named)
        .or_else(claimed)
        .or_else(|| named(xherd_plugin::host::GITHUB))
        .filter(|h| on(h))
        .cloned()
}

impl Default for ActorSettings {
    fn default() -> ActorSettings {
        ActorSettings {
            git_hosts: Vec::new(),
            idle_alert_minutes: 15,
            gate_park_minutes: 30,
            fresh_sessions: true,
            pause_timeout: Duration::from_secs(120),
            delivery_ack: Duration::from_secs(10),
            xherd_bin: "xherd".into(),
            xherd_url: "http://127.0.0.1:4740".into(),
            screen_rules: None,
            toolchain_install: false,
            toolchain_defaults: Default::default(),
            verify_timeout: VERIFY_TIMEOUT,
            pr_poll: Duration::from_secs(300),
            max_session_minutes: 0,
            max_review_loops: 3,
            max_auto_approvals_in_row: 10,
            job_token_budget: 0,
            daily_token_budget: 0,
            max_diff_lines: xherd_core::tripwire::MAX_DIFF_LINES,
            sensitive_paths: Vec::new(),
            disabled_plugins: Vec::new(),
            muted_notifications: Vec::new(),
            suggest_agents: true,
            job_actions: true,
            max_actions_per_job: 12,
            permission_wait: Duration::ZERO,
            trusted_hosts: Vec::new(),
            limit_fallback: Default::default(),
            limit_retry_minutes: 30,
        }
    }
}

/// The actor asks the daemon to ready a job's fallback runtime (#280 R4): the
/// hook file, the skills and the launch line. The daemon writes the files (it
/// holds the plugins and packs) and answers; the actor then moves the job.
pub struct LimitSwitchReq {
    pub job: Job,
    pub to: String,
    pub reply: oneshot::Sender<Result<LimitSwitchReady, ActionError>>,
}

/// What a ready fallback runtime gives the job.
#[derive(Debug)]
pub struct LimitSwitchReady {
    pub launch: Vec<String>,
    pub model: Option<String>,
    pub skills: Vec<xherd_core::agent_def::SkillCopy>,
    /// Model and launch line of every agent of the job, by id: a later stage's
    /// agent must start on the new runtime too.
    pub agents: BTreeMap<String, (Option<String>, Vec<String>)>,
}

#[derive(Clone)]
pub struct Env {
    /// Where `limit_screen_seen` asks the daemon to ready a fallback runtime.
    pub limit_switch: mpsc::UnboundedSender<LimitSwitchReq>,
    /// Asks the daemon to write a job's hook files after a setup copy.
    pub hook_files: mpsc::UnboundedSender<setup::HookFilesReq>,
    /// Reads a provider connection's env at each spawn (R7).
    pub providers: crate::providers::ProviderEnv,
    pub store: Store,
    pub driver: Arc<dyn Driver>,
    pub hub: Hub,
    pub clock: Arc<dyn Clock>,
    pub settings: SettingsHandle,
    pub sup: mpsc::UnboundedSender<SupEvent>,
    /// Flow packs by name.
    pub packs: Arc<BTreeMap<String, Pack>>,
    /// Which of them a job may use now.
    pub pack_gate: crate::packs::PackGate,
    pub git: xherd_git::Git,
    /// Host plugins for pull requests (R-302, D24); `pick_host` chooses one
    /// by the host of the agent's remote.
    pub hosts: Vec<Arc<xherd_plugin::host::Host>>,
    /// `secrets.json`: a host plugin without a token of its own uses the
    /// one kept for the remote's host in Settings → Git access (R-685).
    pub secrets: std::path::PathBuf,
    /// Toolchain plugins in registry order (R-652).
    pub toolchains: Arc<Vec<(String, xherd_plugin::toolchain::Toolchain)>>,
    /// Per runtime plugin: the trust writer (the worktree is marked trusted
    /// before each session: the runtime rewrites that file itself, and may
    /// drop the entry), how to continue its last conversation, and how to
    /// read token usage from its transcript (R-1205).
    pub runtimes: Arc<BTreeMap<String, crate::RuntimeKit>>,
    /// The skills library (`<data>/skills`), copied from at a switch of agent.
    pub skills: std::path::PathBuf,
    /// The data root: action logs live under it (R13).
    pub paths: xherd_core::paths::Paths,
    /// One channel per job for the chat clients (R5).
    pub chat: Arc<crate::chat::ChatHubs>,
}

/// Default limit for a task's `verify:` command.
pub const VERIFY_TIMEOUT: Duration = Duration::from_secs(600);

/// Session losses the daemon answers with a resume by itself, per window.
const AUTO_RESUMES: usize = 2;
const AUTO_RESUME_WINDOW_MS: i64 = 3_600_000;

pub type AgentTx = mpsc::UnboundedSender<Msg>;

pub fn spawn(agent: Job, env: Env) -> AgentTx {
    let (tx, rx) = mpsc::unbounded_channel();
    // Earlier builds also scanned a stopped agent's screen and could block
    // one waiting at a gate on its own words; the scan clears such a block
    // once no failure is shown.
    let auth_screen_block = agent.status == Status::Blocked
        && agent.gate.is_some()
        && agent.block_reason.as_deref() == Some("git access");
    let actions_running = xherd_core::action::running(&agent);
    let actor = Actor {
        job: agent,
        env,
        tx: tx.clone(),
        delivery: None,
        auth_screen_line: None,
        auth_screen_block,
        next_delivery: 0,
        first_unacked: false,
        prompt_on_launch: false,
        resume_session: None,
        resume_unconfirmed: false,
        limit_resumed: false,
        pending_switch: None,
        notified_gate: None,
        auto_resumes: Vec::new(),
        actions_running,
        stopping: BTreeSet::new(),
        push_seq: 0,
        push_applied: 0,
        chat: None,
        chat_resumed: false,
        needs_terminal: false,
        permission_replies: BTreeMap::new(),
        question_from: BTreeMap::new(),
        setup_steps: VecDeque::new(),
        setup_run: 0,
        setup_task: None,
        teardown_steps: VecDeque::new(),
        teardown_run: 0,
        teardown_task: None,
        removal_waiters: Vec::new(),
    };
    tokio::spawn(actor.run(rx));
    tx
}

/// What autonomy would do with the open gate (`Actor::auto_check`).
enum AutoCheck {
    /// Not autonomy's to approve: level `ask`, an Ask hold, no gate, a class
    /// the level does not allow.
    No,
    /// A tripwire or open questions hold it: (gate label, why).
    Held(String, String),
    /// The run limit is reached: (gate label, why).
    Limit(String, String),
    Approve {
        label: String,
        class: xherd_core::domain::Class,
    },
}

struct Actor {
    job: Job,
    env: Env,
    /// Own mailbox, for spawned work to report back.
    tx: AgentTx,
    /// Delivery waiting for acknowledgement: (id, retried).
    delivery: Option<(u64, bool)>,
    /// The auth-failure line last seen on the screen (R-688), so a failure
    /// that stays visible blocks once.
    auth_screen_line: Option<String>,
    /// A git-access block at a gate kept from an earlier build: it ends when
    /// no failure is on the screen.
    auth_screen_block: bool,
    next_delivery: u64,
    /// The first command was typed but no prompt was accepted yet. Claude Code
    /// can start a second session right after the first `session-start` and
    /// lose typed input, so the command stays in `next_prompt` and is typed
    /// again at the next `session-start` until a prompt is submitted.
    first_unacked: bool,
    /// The session was started with `next_prompt` on its launch line
    /// (`promptArgs`): its `session-start` waits for the ack, types nothing.
    prompt_on_launch: bool,
    /// Launch the next session with the runtime's own resume of this session id.
    resume_session: Option<String>,
    /// The last start used a runtime resume and no `session-start` came yet:
    /// if the session dies again, the next resume starts a clean session.
    resume_unconfirmed: bool,
    /// The job resumed from a limit wait (by the retry time or by hand): a
    /// limit seen after that waits at least `limitRetryMinutes` (#280 R6).
    /// In memory only.
    limit_resumed: bool,
    /// The flow triage picked, applied at the agent's next stop (R5).
    pending_switch: Option<PendingSwitch>,
    /// The gate the last `gate` notice was about (once per gate). In memory
    /// only: after a restart the same gate may notify again.
    notified_gate: Option<Gate>,
    /// When the daemon resumed this agent by itself (bounded, see above).
    auto_resumes: Vec<i64>,
    /// What the supervisor was last told about running actions.
    actions_running: bool,
    /// Actions with a stop under way: the screen tick leaves them to it.
    stopping: BTreeSet<String>,
    /// Branch checks started, and the newest one whose push status was
    /// applied: a slower, older check never overwrites a newer one (R3).
    /// In memory only.
    push_seq: u64,
    push_applied: u64,
    /// The Chat view's follower of the session's transcript (R4). In memory;
    /// rebuilt from the chat log after a restart.
    chat: Option<ChatFollow>,
    /// The session being followed was started by a runtime resume: the notice
    /// of its switch says so (R4).
    chat_resumed: bool,
    /// The screen shows an approval prompt that a Codex job's chat has
    /// already told about (R3): one notice per prompt.
    needs_terminal: bool,
    /// The hooks waiting for a permission answer, by card id (R19). In memory:
    /// a restart drops them, so the runtime asks in its own prompt.
    permission_replies: BTreeMap<String, PendingPermission>,
    /// Questions answered with keys, by id: the option's label and where the
    /// answer came from, until the question's tool result arrives (R22).
    question_from: BTreeMap<String, (String, AnsweredFrom)>,
    /// Setup steps of this attempt still to run (#340), as the profile was
    /// when it began.
    setup_steps: VecDeque<setup::Step>,
    /// The setup step that was started last.
    setup_run: u64,
    /// The task of that step: aborting it kills the step's processes.
    setup_task: Option<tokio::task::JoinHandle<()>>,
    /// The same three for the teardown commands (#362), apart from setup's:
    /// ending a session must not end a teardown.
    teardown_steps: VecDeque<String>,
    teardown_run: u64,
    teardown_task: Option<tokio::task::JoinHandle<()>>,
    /// Waiting for the teardown to end (`Msg::Removal`).
    removal_waiters: Vec<oneshot::Sender<Result<(), ActionError>>>,
}

/// Most permission requests that wait at once for one job (R19).
const PERMISSIONS_MAX: usize = 16;

/// An Activity entry of a question card: kind, id, summary, how it ended.
type CardLog = (&'static str, String, String, Option<&'static str>);

/// A card's summary as Activity keeps it: one line, at most 120 characters.
fn card_summary(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(120).collect()
}

/// Most bytes of the transcript one read takes.
const CHAT_READ_MAX: usize = 1024 * 1024;
/// A transcript line longer than this is dropped (and counted unknown).
const CHAT_LINE_MAX: usize = 16 * 1024 * 1024;
/// How long the follower keeps reading after the job left the live states.
const CHAT_SETTLE_MS: i64 = 30_000;

/// Where the follower is in one session's transcript.
struct ChatFollow {
    session: String,
    /// The transcript, once found.
    file: Option<PathBuf>,
    /// The next byte to read.
    offset: u64,
    /// The bytes before `offset` that did not end a line yet.
    partial: Vec<u8>,
    /// A read is in flight: one at a time.
    reading: bool,
    /// The session changed or the job left the live states: read to the end
    /// of the file, then switch (or stop).
    leaving: bool,
    /// The job left the live states: the follower keeps reading on the screen
    /// tick until this time, for a line the runtime writes after the Stop.
    settle_until: Option<i64>,
    mapper: xherd_core::chat::Mapper,
    log: crate::chat::ChatLog,
    state: crate::chat::State,
}

impl Actor {
    /// Agents from before `visited_stages`: rebuild it once from their
    /// `stage.enter` / `gate.open` events, oldest first.
    async fn backfill_stages(&mut self) {
        if !self.job.visited_stages.is_empty() || self.job.stage.is_none() {
            return;
        }
        let Ok(mut events) = self.env.store.events(&self.job.id, 100_000).await else {
            return;
        };
        events.reverse();
        for e in events {
            if !matches!(e.kind.as_str(), "xap.stage.enter" | "xap.gate.open") {
                continue;
            }
            let stage = e.payload.as_ref().and_then(|p| p["args"]["stage"].as_str());
            if let Some(s) = stage
                && !self.job.visited_stages.iter().any(|v| v == s)
            {
                self.job.visited_stages.push(s.to_string());
            }
        }
        self.job.note_stage();
        if let Err(err) = self.env.store.put_job(&self.job).await {
            tracing::error!(agent = %self.job.name, %err, "agent not stored");
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        self.backfill_stages().await;
        self.lose_permissions().await;
        self.fail_interrupted_setup().await;
        self.fail_interrupted_teardown().await;
        while let Some(msg) = rx.recv().await {
            match msg {
                Msg::Report(r, origin, reply) => {
                    let res = self.on_report(r, origin).await;
                    if let Some(reply) = reply {
                        let _ = reply.send(res);
                    }
                }
                Msg::User(action, reply) => {
                    let res = self.on_user(action).await.map(|()| self.job.clone());
                    let _ = reply.send(res);
                }
                Msg::Xap(call, reply) => {
                    let _ = reply.send(self.on_xap(call).await);
                }
                Msg::Pick(call, plan, reply) => {
                    let _ = reply.send(self.on_pick(call, plan).await);
                }
                Msg::Tick(t) => self.on_tick(t).await,
                Msg::Permission(req, reply) => self.on_permission(req, reply).await,
                Msg::PermissionInput(pid, reply) => {
                    let _ = reply.send(self.permission_input(&pid));
                }
                Msg::Acp(ev) => self.on_acp(ev),
                Msg::Sessions(alive) => self.kill_unknown_actions(&alive),
                Msg::WorkDone { generation, result } => {
                    if generation != self.job.generation && !result.outlives_generation() {
                        tracing::debug!(agent = %self.job.name, "dropping stale async result");
                        continue;
                    }
                    self.on_work(result).await;
                }
                Msg::Retire(reply) => {
                    let res = self.retire().await;
                    let ok = res.is_ok();
                    let _ = reply.send(res);
                    if ok {
                        return;
                    }
                }
                Msg::Removal(reply) => self.removal_waiters.push(reply),
            }
            // Whatever ended the teardown: its last step, a failure or a skip.
            self.answer_removal_waiters();
        }
    }

    fn answer_removal_waiters(&mut self) {
        if self.tearing_down() {
            return;
        }
        for reply in std::mem::take(&mut self.removal_waiters) {
            let _ = reply.send(self.removal_outcome());
        }
    }

    fn removal_outcome(&self) -> Result<(), ActionError> {
        if self.job.worktree_removed_at.is_some() {
            return Ok(());
        }
        let name = &self.job.name;
        Err(match &self.job.teardown {
            Some(s) if s.state == SetupState::Failed => refuse(
                "teardown_failed",
                format!("{name}: teardown failed, the worktree is kept"),
            ),
            Some(Setup {
                output: Some(e), ..
            }) => refuse("git", e.clone()),
            _ => refuse(
                "not_allowed",
                format!("{name}: the worktree was not removed"),
            ),
        })
    }

    fn ctx(&self) -> JobCtx {
        JobCtx {
            id: self.job.id.clone(),
            name: self.job.name.clone(),
            workdir: PathBuf::from(self.job.workdir.clone().unwrap_or_else(|| ".".into())),
            env: Vec::new(),
            driver: self.job.driver,
            resume: None,
        }
    }

    fn now(&self) -> i64 {
        self.env.clock.now()
    }

    async fn log(&self, id: Option<String>, kind: &str, payload: Option<Value>) {
        let e = Event {
            id: id.unwrap_or_else(xherd_core::new_id),
            job_id: self.job.id.clone(),
            kind: kind.to_string(),
            payload,
            at: self.now(),
        };
        if let Err(err) = self.env.store.insert_event(e).await {
            tracing::error!(agent = %self.job.name, %err, "event not stored");
        }
    }

    /// R9: a card's entry in the job's Activity: `id` is `("pid" | "qid", id)`,
    /// `how` says how it ended without an answer.
    async fn log_card(
        &self,
        kind: &str,
        id: Option<(&str, &str)>,
        tool: &str,
        summary: &str,
        how: Option<&str>,
    ) {
        let mut p = json!({"tool": tool, "summary": card_summary(summary)});
        if let Some((key, id)) = id {
            p[key] = id.into();
        }
        if let Some(how) = how {
            p["how"] = how.into();
        }
        self.log(None, kind, Some(p)).await;
    }

    /// R-688: an authentication failure (a host command's error or the
    /// terminal screen) blocks a live agent with the reason `git access`;
    /// others are only notified. Returns whether `text` was one.
    async fn git_access_failed(&mut self, source: &str, text: &str) -> bool {
        let Some(line) = xherd_core::git_auth::failing_line(text) else {
            return false;
        };
        let host = self
            .job
            .pr_url
            .as_deref()
            .and_then(|u| u.split("//").nth(1))
            .and_then(|r| r.split('/').next())
            .unwrap_or("<host>")
            .to_string();
        self.log(
            None,
            "git-access-failed",
            Some(json!({"source": source, "line": line})),
        )
        .await;
        let msg = format!(
            "{}: git access failed ({line}). Run `xherd git doctor {host}` or open Settings → Git access",
            self.job.name
        );
        let before = self.job.status;
        if self.job.fire(Trigger::Blocked, self.now()).is_some() {
            self.job.screen_blocked = false;
            self.job.block_reason = Some("git access".into());
            self.commit(before).await;
        }
        self.notify("blocked", msg);
        true
    }

    /// Clears a git-access block once a host command works again, or the
    /// failure has left the screen. An agent waiting at a gate goes back to
    /// waiting, not to running.
    async fn git_access_ok(&mut self) {
        self.auth_screen_block = false;
        if self.job.block_reason.as_deref() == Some("git access") {
            let before = self.job.status;
            let t = if self.job.gate.is_some() {
                Trigger::StoppedAtGate
            } else {
                Trigger::Working
            };
            self.job.fire(t, self.now());
            self.commit(before).await;
        }
    }

    /// The host plugin for a remote on `remote_host` (`None` = unknown),
    /// unless it is switched off.
    fn host_for(&self, remote_host: Option<&str>) -> Option<Arc<xherd_plugin::host::Host>> {
        let settings = self.env.settings.get();
        pick_host(
            &self.env.hosts,
            &settings.git_hosts,
            &settings.disabled_plugins,
            remote_host,
        )
        .map(|h| with_git_token(h, remote_host, &settings.git_hosts, &self.env.secrets))
    }

    /// The host plugin for the agent's pull request.
    fn host(&self) -> Option<Arc<xherd_plugin::host::Host>> {
        let url = self.job.pr_url.as_deref();
        self.host_for(url.and_then(crate::git_access::remote_host).as_deref())
    }

    fn notify(&self, kind: &str, text: String) {
        if self
            .env
            .settings
            .get()
            .muted_notifications
            .iter()
            .any(|k| k == kind)
        {
            return;
        }
        let _ = self.env.hub.send(Change::Notify {
            job_id: self.job.id.clone(),
            kind: kind.into(),
            text,
        });
    }

    /// A chat card (permission request or question) now waits for the user:
    /// `"<name>: <what>: <summary>"`, the summary cut to 120 characters.
    fn notify_waiting(&self, what: &str, summary: &str) {
        let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = format!(
            "{}: {what}: {}",
            self.job.name,
            summary.chars().take(120).collect::<String>()
        );
        self.notify("waiting", text);
    }

    /// Tell the user once that the agent waits at its gate (#133). Called
    /// after a stop's auto-approval, so a gate autonomy approved is gone by
    /// then and sends nothing. Never document or question text.
    fn notify_gate(&mut self) {
        if !matches!(self.job.status, Status::WaitingInput | Status::Idle) {
            return;
        }
        let Some(gate) = &self.job.gate else {
            return;
        };
        if self.notified_gate.as_ref() == Some(gate) {
            return;
        }
        let mut text = format!("{}: {} waits for you", self.job.name, gate.label());
        if let Some(hold) = gate.hold() {
            let hold = hold.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push_str(": ");
            text.extend(hold.chars().take(160));
        }
        self.notified_gate = Some(gate.clone());
        self.notify("gate", text);
    }

    /// Offer to save this job's setup as an agent (R30): once, for a job with
    /// no agent, while `suggestAgents` is on. One notice, never a modal.
    fn offer_agent(&mut self, reason: &str) {
        if !self.job.agents.is_empty()
            || self.job.suggestion.is_some()
            || !self.env.settings.get().suggest_agents
        {
            return;
        }
        self.job.suggestion = Some(xherd_core::job::Suggestion {
            reason: reason.into(),
            at: self.now(),
            dismissed: false,
        });
        self.notify(
            "suggestion",
            format!("{}: save this setup as an agent?", self.job.name),
        );
    }

    /// Keep a text the user wrote to this job, for the agent draft (R31).
    /// Only jobs without an agent: those are the ones that may become one.
    async fn keep_note(&self, text: &str) {
        let text = text.trim();
        if !self.job.agents.is_empty() || text.is_empty() {
            return;
        }
        if let Err(e) = self
            .env
            .store
            .add_note(&self.job.id, text, self.now())
            .await
        {
            tracing::warn!(job = %self.job.name, error = %e, "note not stored");
        }
    }

    /// `.xherd/spec/user-notes.md` (R31): what the user told this job, for
    /// the ship prompt's agent draft. Only the user's own texts; ticket and
    /// PR text never go in.
    async fn write_user_notes(&self) {
        if !self.job.agents.is_empty() {
            return;
        }
        let Ok(wd) = self.workdir() else {
            return;
        };
        let notes = self.env.store.notes(&self.job.id).await.unwrap_or_default();
        let mut text = String::from(
            "# What the user told this job\n\nOne item per message, oldest first.\n\n",
        );
        for (n, _) in &notes {
            let one: String = n.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push_str("- ");
            text.extend(one.chars().take(500));
            text.push('\n');
        }
        if notes.is_empty() {
            text.push_str("None.\n");
        }
        let dir = wd.join(xherd_flow::xap::SPEC_DIR);
        let written = std::fs::create_dir_all(&dir).and_then(|()| {
            xherd_core::paths::write_atomic(&dir.join("user-notes.md"), text.as_bytes(), None)
        });
        if let Err(e) = written {
            tracing::warn!(job = %self.job.name, error = %e, "user-notes.md not written");
        }
    }

    /// Persist and publish; tell the supervisor when the status moved.
    async fn commit(&mut self, before: Status) {
        if !self.job.status.is_live() {
            self.end_cards().await;
        }
        self.job.note_stage();
        if !self.job.status.is_live() {
            self.job.pause_requested_at = None;
        }
        // R12a: the port block stays with the job while an action runs.
        let running = xherd_core::action::running(&self.job);
        if !self.job.status.is_live() && !running {
            self.job.port_base = None;
        }
        // A limit wait lasts only while the job is paused (#280 R6): any other
        // way out of the pause (ship again, promote, mark done…) ends it.
        if self.job.status != Status::Paused {
            self.job.limit_wait = None;
        }
        // Every end of the session ends an Ask hold (queued = still starting).
        if !self.job.status.is_live() && self.job.status != Status::Queued {
            self.job.ask_hold = None;
        }
        // R4: a gate autonomy will approve at the stop does not wait for the
        // user while the agent still runs.
        self.job.auto_approve_pending = self.job.status == Status::Running
            && matches!(self.auto_check(), AutoCheck::Approve { .. });
        // R-518: choices are offered only while the job waits for a typed
        // answer; a waiting card has its own buttons.
        let asked = match &self.job.gate {
            Some(Gate::Question { text }) => Some(text.as_str()),
            Some(_) => None,
            None => self.job.last_message.as_deref(),
        };
        let typed = matches!(
            self.job.status,
            Status::WaitingInput | Status::Idle | Status::Parked
        ) && self.job.waiting.is_empty();
        self.job.choices = asked
            .filter(|_| typed)
            .map(xherd_core::choices::parse)
            .unwrap_or_default();
        if self.job.gate.is_none() {
            self.notified_gate = None;
        }
        // R30: a job without an agent that is done (merged, or marked done)
        // offers to save its setup. Cancelled and failed jobs never do.
        if self.job.status == Status::Done && before != Status::Done {
            let reason = if self.job.flow.is_none() {
                "marked-done"
            } else {
                "done"
            };
            self.offer_agent(reason);
        }
        if let Err(err) = self.env.store.put_job(&self.job).await {
            tracing::error!(agent = %self.job.name, %err, "agent not stored");
        }
        let _ = self.env.hub.send(Change::Job {
            job: Box::new(self.job.clone()),
        });
        if running != self.actions_running {
            self.actions_running = running;
            let _ = self.env.sup.send(SupEvent::ActionsRunning {
                id: self.job.id.clone(),
                running,
            });
        }
        // R12: a paused, cancelled or done job leaves no action running.
        if matches!(
            self.job.status,
            Status::Paused | Status::Cancelled | Status::Done
        ) {
            for id in self.running_action_ids() {
                self.begin_stop(&id, None).await;
            }
        }
        if self.job.status != before {
            tracing::info!(agent = %self.job.name, from = %before, to = %self.job.status, "status");
            let _ = self.env.sup.send(SupEvent::StatusChanged {
                id: self.job.id.clone(),
                to: self.job.status,
            });
            // No tick or hook reads the transcript any more: read what is left (R4).
            if before.is_live() && !self.job.status.is_live() {
                self.chat_poll();
            }
        }
    }

    async fn end_session(&mut self) {
        self.abort_setup().await;
        if let Err(e) = self.env.driver.stop(&self.ctx()).await {
            tracing::warn!(agent = %self.job.name, error = %e, "stopping session failed");
        }
        self.end_cards().await;
        self.revoke_tokens().await;
        self.delivery = None;
    }

    /// S1: only an ended job without a worktree or a running action retires.
    async fn retire(&mut self) -> Result<(), ActionError> {
        if !matches!(self.job.status, Status::Done | Status::Cancelled) {
            return Err(refuse(
                "not_allowed",
                format!(
                    "{} is {}: only a done or cancelled job can be deleted",
                    self.job.name, self.job.status
                ),
            ));
        }
        if self.job.worktree_removed_at.is_none() && self.job.workdir.is_some() {
            return Err(refuse(
                "not_allowed",
                format!("{} still has its worktree", self.job.name),
            ));
        }
        if self.actions_running {
            return Err(refuse(
                "not_allowed",
                format!("an action of {} is running", self.job.name),
            ));
        }
        self.revoke_tokens().await;
        Ok(())
    }

    async fn revoke_tokens(&self) {
        for kind in [TOKEN_JOB, TOKEN_AGENT] {
            if let Err(e) = self
                .env
                .store
                .revoke_tokens(kind, &self.job.id, self.now())
                .await
            {
                tracing::error!(job = %self.job.name, error = %e, "revoking job tokens failed");
            }
        }
    }

    // ---- reports -------------------------------------------------------------

    async fn on_report(&mut self, r: Report, origin: Origin) -> ReportResult {
        if origin == Origin::Job && !r.event.is_frequent() {
            match self.env.store.event_exists(&r.id).await {
                Ok(true) => return ReportResult::Duplicate,
                Ok(false) => {}
                Err(e) => tracing::error!(%e, "event lookup failed"),
            }
        }
        if origin == Origin::Job
            && matches!(r.event, ReportEvent::Stop | ReportEvent::Idle)
            && self.job.status.is_live()
            && self.job.gate.is_none()
            && r.seq > self.job.last_seq
        {
            self.infer_gate().await;
        }
        // Before the report applies: it unblocks only once no card waits.
        if origin == Origin::Job && r.seq > self.job.last_seq {
            self.end_answered_in_terminal(&r).await;
        }
        let before = self.job.status;
        let now = self.now();
        let outcome = apply_report(&mut self.job, &r, origin, now);
        let (result, effects) = match outcome {
            Outcome::Stale => (ReportResult::Stale, Vec::new()),
            Outcome::Dormant => (ReportResult::Dormant, Vec::new()),
            Outcome::Applied { effects, .. } => (ReportResult::Applied, effects),
        };
        if result != ReportResult::Applied || !r.event.is_frequent() {
            let kind = match origin {
                Origin::Job => format!("report.{}", r.event.as_str()),
                Origin::Daemon => format!("screen.{}", r.event.as_str()),
            };
            let id = (origin == Origin::Job).then(|| r.id.clone());
            let payload = json!({"seq": r.seq, "result": result, "payload": r.payload});
            self.log(id, &kind, Some(payload)).await;
        }
        // Before anything reads the new session's lines (#394 R3).
        if result == ReportResult::Applied && r.event == ReportEvent::SessionStart {
            self.chat_pin_agent();
        }
        // Stale reports change nothing but the sequence bookkeeping is untouched;
        // dormant ones may still have updated last_seq or released the session.
        if result != ReportResult::Stale {
            self.commit(before).await;
        }
        for e in effects {
            match e {
                Effect::Notify(text) => {
                    self.log(None, "notify", Some(json!({"text": text}))).await;
                    self.notify("blocked", text);
                }
                Effect::DeliveryAck => {
                    self.delivery = None;
                    if self.first_unacked {
                        self.first_unacked = false;
                        self.job.next_prompt = None;
                        self.commit(self.job.status).await;
                    }
                }
                Effect::UserPrompted => self.log(None, "user-prompted", None).await,
                Effect::AfterStop => {
                    self.measure_usage();
                    self.check_branch_commits();
                    // A pause waits for the handoff note; the stop after it
                    // ends the session. Earlier stops (the turn that was
                    // running) change nothing, and no approval happens now.
                    if let Some(asked) = self.job.pause_requested_at {
                        if self.job.handoff_at.is_some_and(|h| h >= asked) {
                            self.finish_pause(false).await;
                        }
                        continue;
                    }
                    // R-024: a background task (a subagent, say) still runs,
                    // and a fresh session or the move to watching would kill
                    // it. Its result starts another turn; that stop decides.
                    let running = xherd_core::report::background_running(&r.payload);
                    if running > 0 {
                        self.log(None, "background-running", Some(json!({"tasks": running})))
                            .await;
                        continue;
                    }
                    // R7: an Ask session stays open while the agent only
                    // answers; flow work ends the hold.
                    if self.job.ask_hold.is_some() {
                        continue;
                    }
                    if self.apply_pending_switch().await {
                        continue;
                    }
                    self.try_auto_approve().await;
                    self.notify_gate();
                    self.after_ship().await;
                }
            }
        }
        if result == ReportResult::Applied && r.event == ReportEvent::SessionStart {
            self.resume_unconfirmed = false;
        }
        // The runtime wrote to its transcript: read it now, not at the tick.
        if result == ReportResult::Applied
            && matches!(
                r.event,
                ReportEvent::PostToolUse | ReportEvent::UserPromptSubmit | ReportEvent::Stop
            )
        {
            self.chat_poll();
        }
        if result == ReportResult::Applied
            && r.event == ReportEvent::SessionStart
            && self.job.next_prompt.is_some()
        {
            if std::mem::take(&mut self.prompt_on_launch) {
                // Submitted by the runtime; the ack clears `next_prompt`.
                self.first_unacked = true;
                let text = self.job.next_prompt.clone();
                self.log(
                    None,
                    "first-prompt",
                    Some(json!({"text": text, "onLaunch": true})),
                )
                .await;
            } else {
                self.send_first_prompt().await;
            }
        }
        result
    }

    /// Read the session's tokens from the runtime's transcript (slow: spawned,
    /// back as `WorkDone`). Cumulative, so a dropped result is made up by the
    /// next stop. Without a session id or a runtime that has transcripts there
    /// is nothing to measure.
    fn measure_usage(&self) {
        let kit = self.runtime_kit();
        let (Some(session), Some(r), Some(usage)) = (
            self.job.session.clone(),
            kit.and_then(|k| k.resume.clone()),
            kit.and_then(|k| k.usage.clone()),
        ) else {
            return;
        };
        let (tx, generation) = (self.tx.clone(), self.job.generation);
        let scratch = self.workdir().ok().map(|w| w.join(".xherd"));
        let (provider, model) = self.provider_choice();
        let (providers, id, runtime) = (
            self.env.providers.clone(),
            self.job.id.clone(),
            self.runtime_name().to_string(),
        );
        tokio::spawn(async move {
            let p = providers
                .parts(&id, provider.as_deref(), &runtime, model.as_deref())
                .await
                .unwrap_or_default();
            let r = r.launched(p.prefix, p.args);
            // The transcript is in the agent user's home (R-1203).
            let env = xherd_core::runner::agent_env;
            let Some(text) = r.read(&session, &env, scratch.as_deref()).await else {
                return;
            };
            let tokens = usage.totals(&text).budget_tokens();
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::Usage { session, tokens },
            });
        });
    }

    /// Reads what the runtime appended to the session's transcript, for the
    /// Chat view (R4). A no-op without a live session or a runtime with
    /// `chat`; one read at a time, slow work spawned and back as
    /// `WorkResult::ChatRead`.
    fn chat_poll(&mut self) {
        // An ACP job has no transcript file: its updates arrive as `Msg::Acp`.
        if self.job.driver == xherd_core::job::Driver::Acp {
            return;
        }
        let live = self.job.status.is_live();
        let Some(resume) = self
            .runtime_kit()
            .filter(|k| k.terminal.as_ref().is_some_and(|t| t.chat.is_some()))
            .and_then(|k| k.resume.clone())
        else {
            return;
        };
        if self.chat.is_none() {
            let (true, Some(session)) = (live, self.job.session.clone()) else {
                return;
            };
            self.chat = Some(self.new_chat_follow(&session));
        }
        // Settling: live again ends it; otherwise stop once the period is over.
        let now = self.now();
        if let Some(f) = self.chat.as_mut()
            && let Some(until) = f.settle_until
        {
            if live {
                f.settle_until = None;
            } else if now >= until {
                self.chat = None;
                return;
            }
        }
        // A session change or the end of the live states: the followed file
        // is read to its end first (no tick or hook comes after that).
        let leaving = self.chat_leaving();
        let Some(f) = self.chat.as_mut() else {
            return;
        };
        f.leaving = leaving;
        if f.reading {
            return;
        }
        f.reading = true;
        let session = f.session.clone();
        let (file, offset) = (f.file.clone(), f.offset);
        let (tx, generation) = (self.tx.clone(), self.job.generation);
        tokio::spawn(async move {
            let env = xherd_core::runner::agent_env;
            let file = match file {
                Some(f) => Some(f),
                None => resume.transcript_file(&session, &env).await,
            };
            let read = match &file {
                Some(path) => xherd_core::runner::read_from(path, offset, CHAT_READ_MAX)
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::ChatRead {
                    session,
                    file,
                    offset,
                    read,
                },
            });
        });
    }

    /// The follower's file is to be read to its end and left: the job is no
    /// longer live, or its session is another one (R4).
    fn chat_leaving(&self) -> bool {
        !self.job.status.is_live()
            || self
                .job
                .session
                .as_deref()
                .is_some_and(|s| self.chat.as_ref().is_some_and(|f| f.session != s))
    }

    /// How the runtime's transcript is written (R2).
    fn chat_format(&self) -> xherd_core::chat::Format {
        use xherd_core::chat::Format;
        use xherd_plugin::runtime::ChatFormat;
        if self.job.driver == xherd_core::job::Driver::Acp {
            return Format::Acp;
        }
        match self
            .runtime_kit()
            .and_then(|k| k.terminal.as_ref())
            .and_then(|t| t.chat.as_ref())
            .map(|c| c.format)
        {
            Some(ChatFormat::CodexJsonl) => Format::Codex,
            _ => Format::Claude,
        }
    }

    /// An update (or the end of a prompt) from the ACP session becomes chat
    /// events, logged and published like a transcript's (R6). The follower
    /// has no file; it is made on the first message.
    fn on_acp(&mut self, ev: AcpEvent) {
        if self.job.driver != xherd_core::job::Driver::Acp {
            return;
        }
        let session = self.job.session.clone().unwrap_or_else(|| "acp".into());
        if self.chat.is_none() {
            self.chat = Some(self.new_chat_follow(&session));
        }
        let Some(f) = self.chat.as_mut() else {
            return;
        };
        let bodies = match ev {
            AcpEvent::Update(update) => f.mapper.line(&update),
            AcpEvent::PromptEnd => f.mapper.flush(),
        };
        if !bodies.is_empty() {
            self.chat_emit(&session, bodies.into_iter().map(|b| (b, None)).collect());
        }
    }

    /// An approval prompt is on a Codex job's screen: Codex has no blocking
    /// permission hook, so the chat says the terminal is where to answer
    /// (R3). One notice per prompt; it can come again once the prompt is gone.
    fn chat_needs_terminal(&mut self, shown: bool) {
        use xherd_core::chat::{ChatBody, Format, NoticeKind};
        if !shown {
            self.needs_terminal = false;
            return;
        }
        if self.needs_terminal || self.chat_format() != Format::Codex {
            return;
        }
        let Some(session) = self.chat.as_ref().map(|f| f.session.clone()) else {
            return;
        };
        self.needs_terminal = true;
        let body = ChatBody::Notice {
            notice: NoticeKind::NeedsTerminal,
            text: "Codex asks for approval: answer it in the terminal".into(),
        };
        self.chat_emit(&session, vec![(body, None)]);
    }

    /// The follower of `session`, resumed from the chat log: the position is
    /// the larger of `state.json` and the end of the last logged line of the
    /// session, so a crash between the append and the state save neither
    /// repeats nor skips lines; the mapper knows the tools and questions
    /// already logged, so their results still update them (R5).
    fn new_chat_follow(&self, session: &str) -> ChatFollow {
        use xherd_core::chat::{ChatBody, Mapper, ToolMeta};
        let log = crate::chat::ChatLog::new(&self.env.paths, &self.job.id);
        let state = log.load_state();
        let logged = log.replay(0);
        let prefix = self
            .job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .and_then(|p| p.install.get(self.runtime_name()))
            .map(|i| i.prefix.clone());
        let mut mapper = Mapper::with_format(prefix, self.chat_format());
        for e in &logged {
            match &e.body {
                ChatBody::Tool {
                    id,
                    name,
                    summary,
                    path,
                    ..
                } => {
                    let meta = ToolMeta {
                        name: name.clone(),
                        summary: summary.clone(),
                        path: path.clone(),
                    };
                    mapper.tools.insert(id.clone(), meta);
                }
                ChatBody::Question { id, questions, .. } => {
                    mapper.questions.insert(id.clone(), questions.clone());
                }
                _ => {}
            }
        }
        let logged_end = logged.iter().rev().find_map(|e| {
            (e.session.as_deref() == Some(session))
                .then_some(e.end)
                .flatten()
        });
        let offset = state
            .positions
            .get(session)
            .copied()
            .into_iter()
            .chain(logged_end)
            .max()
            .unwrap_or(0);
        ChatFollow {
            session: session.to_string(),
            file: None,
            offset,
            partial: Vec::new(),
            reading: false,
            leaving: false,
            settle_until: None,
            mapper,
            log,
            state,
        }
    }

    /// What `chat_poll` read: the complete lines become events, logged and
    /// published (R4, R5). A file shorter than the position was replaced: it
    /// is read again from its start. A full read is followed by another.
    async fn on_chat_read(
        &mut self,
        session: String,
        file: Option<PathBuf>,
        offset: u64,
        read: Option<(Vec<u8>, u64)>,
    ) {
        use xherd_core::chat::{ChatBody, NoticeKind};
        let Some(f) = self
            .chat
            .as_mut()
            .filter(|f| f.session == session && f.offset == offset)
        else {
            return;
        };
        f.reading = false;
        if f.file.is_none() {
            f.file = file;
        }
        let Some((bytes, len)) = read else {
            // No transcript to read: nothing is left to drain.
            if self.chat_leaving() && !self.chat_settling() {
                self.chat_finish();
            }
            return;
        };
        let mut bodies: Vec<(ChatBody, Option<u64>)> = Vec::new();
        let again;
        if len < f.offset {
            f.offset = 0;
            f.partial.clear();
            bodies.push((
                ChatBody::Notice {
                    notice: NoticeKind::NewSession,
                    text: "The transcript was replaced".into(),
                },
                None,
            ));
            again = true;
        } else {
            again = bytes.len() >= CHAT_READ_MAX;
            let new_offset = f.offset + bytes.len() as u64;
            let mut buf = std::mem::take(&mut f.partial);
            buf.extend_from_slice(&bytes);
            let start = new_offset - buf.len() as u64;
            let mut from = 0;
            while let Some(nl) = buf[from..].iter().position(|b| *b == b'\n') {
                let end = start + (from + nl + 1) as u64;
                let text = String::from_utf8_lossy(&buf[from..from + nl]).into_owned();
                from += nl + 1;
                if text.trim().is_empty() {
                    continue;
                }
                bodies.extend(f.mapper.line(&text).into_iter().map(|b| (b, Some(end))));
            }
            if buf.len() - from > CHAT_LINE_MAX {
                f.state.unknown += 1;
            } else {
                f.partial = buf[from..].to_vec();
            }
            f.offset = new_offset;
        }
        let before = self.job.status;
        let (changed, logs) = self.track_questions(&mut bodies);
        self.chat_emit(&session, bodies);
        for (kind, qid, summary, how) in logs {
            let id = Some(("qid", qid.as_str()));
            self.log_card(kind, id, xherd_core::chat::QUESTION_TOOL, &summary, how)
                .await;
        }
        if changed {
            self.commit(before).await;
        }
        if again {
            self.chat_poll();
        } else if self.chat_leaving() && !self.chat_settling() {
            self.chat_finish();
        }
    }

    /// The job is out of the live states and its follower is in the settle
    /// period: reads go on, `chat_finish` is not called again.
    fn chat_settling(&self) -> bool {
        !self.job.status.is_live() && self.chat.as_ref().is_some_and(|f| f.settle_until.is_some())
    }

    /// Questions in the bodies read (R21, R23): one that opens becomes a
    /// waiting card; one whose result arrived leaves `waiting`, and shows who
    /// answered it when xherd typed the answer. Returns whether `waiting`
    /// changed, and the Activity entries (kind, id, summary, how) to log (R9).
    fn track_questions(
        &mut self,
        bodies: &mut [(xherd_core::chat::ChatBody, Option<u64>)],
    ) -> (bool, Vec<CardLog>) {
        use xherd_core::chat::{ChatBody, QUESTION_TOOL, Resolution};
        use xherd_core::job::{WaitKind, Waiting};
        let mut changed = false;
        let mut logs = Vec::new();
        for (body, _) in bodies {
            let ChatBody::Question {
                id,
                questions,
                answerable,
                state,
            } = body
            else {
                continue;
            };
            let at = self.job.waiting.iter().position(|w| w.id == *id);
            match state {
                // A late transcript read must not bring a card back.
                Resolution::Waiting if at.is_none() && self.job.status.is_live() => {
                    self.job.waiting.push(Waiting {
                        id: id.clone(),
                        kind: WaitKind::Question,
                        since: self.now(),
                        tool: Some(QUESTION_TOOL.into()),
                        summary: questions
                            .first()
                            .map(|q| q.question.clone())
                            .unwrap_or_default(),
                        options: Vec::new(),
                        questions: questions.clone(),
                        answerable: *answerable,
                    });
                    let first = questions.first().map_or("", |q| q.question.as_str());
                    self.notify_waiting("asks", first);
                    logs.push(("question.asked", id.clone(), first.to_string(), None));
                    changed = true;
                }
                Resolution::InTerminal => {
                    // Still a card: xherd did not answer it.
                    if let Some(i) = at {
                        let w = self.job.waiting.remove(i);
                        let how = Some("in-terminal");
                        logs.push(("question.ended", w.id, w.summary, how));
                        changed = true;
                    }
                    if let Some((answer, from)) = self.question_from.remove(id.as_str()) {
                        *state = Resolution::Answered { answer, from };
                    }
                }
                _ => {}
            }
        }
        (changed, logs)
    }

    /// The short name of the agent the job runs now (#394 R1).
    fn chat_agent(&self) -> Option<String> {
        self.job
            .agent()
            .map(|a| xherd_core::agent_def::label(&a.name, a.source.as_deref()).to_string())
    }

    /// A session started: keep its agent's name, so lines read after the
    /// agent changes are not relabelled (#394 R3).
    fn chat_pin_agent(&mut self) {
        let chats = self.job.driver == xherd_core::job::Driver::Acp
            || self
                .runtime_kit()
                .is_some_and(|k| k.terminal.as_ref().is_some_and(|t| t.chat.is_some()));
        let (true, Some(session)) = (chats, self.job.session.clone()) else {
            return;
        };
        let agent = self.chat_agent();
        // A follower saves its whole state: write into it when there is one.
        if let Some(f) = self.chat.as_mut() {
            f.state.agents.insert(session, agent);
            if let Err(e) = f.log.save_state(&f.state) {
                tracing::warn!(job = %self.job.id, error = %e, "chat state not saved");
            }
        } else {
            let log = crate::chat::ChatLog::new(&self.env.paths, &self.job.id);
            let mut state = log.load_state();
            state.agents.insert(session, agent);
            if let Err(e) = log.save_state(&state) {
                tracing::warn!(job = %self.job.id, error = %e, "chat state not saved");
            }
        }
    }

    /// Logs and publishes bodies as the followed session's events: one append
    /// and one state save for the batch (R4, R5).
    fn chat_emit(&mut self, session: &str, bodies: Vec<(xherd_core::chat::ChatBody, Option<u64>)>) {
        use xherd_core::chat::{ChatBody, ChatEvent};
        let now = self.now();
        let job_id = self.job.id.clone();
        let current = self.chat_agent();
        let Some(f) = self.chat.as_mut() else {
            return;
        };
        // No entry: a session from before the pin, or ACP's placeholder id.
        let agent = f.state.agents.get(session).cloned().unwrap_or(current);
        let unknown_before = f.state.unknown;
        let mut events = Vec::new();
        for (body, end) in bodies {
            if matches!(body, ChatBody::Unknown { .. }) {
                f.state.unknown += 1;
            }
            f.state.seq += 1;
            events.push(ChatEvent {
                seq: f.state.seq,
                at: now,
                session: Some(session.to_string()),
                end,
                agent: agent.clone(),
                body,
            });
        }
        f.state.positions.insert(session.to_string(), f.offset);
        match f.log.append(&events) {
            Ok(dropped) => f.mapper.forget(dropped.iter().map(String::as_str)),
            Err(e) => tracing::warn!(job = %job_id, error = %e, "chat log not written"),
        }
        if let Err(e) = f.log.save_state(&f.state) {
            tracing::warn!(job = %job_id, error = %e, "chat state not saved");
        }
        let unknown = f.state.unknown;
        for e in events {
            if !matches!(e.body, ChatBody::Unknown { .. }) {
                self.env
                    .chat
                    .publish(&job_id, crate::chat::ChatMsg::Event(e));
            }
        }
        if unknown != unknown_before {
            self.env
                .chat
                .publish(&job_id, crate::chat::ChatMsg::Unknown(unknown));
        }
    }

    /// The followed file was read to its end and is left: the follower stops
    /// (the job is no longer live) or moves to the job's new session, with a
    /// notice saying why (an Ask, a runtime resume, a new session) (R4).
    fn chat_finish(&mut self) {
        use xherd_core::chat::{ChatBody, NoticeKind};
        let (true, Some(session)) = (self.job.status.is_live(), self.job.session.clone()) else {
            // The job is not live: keep the follower for a settle period, since
            // the runtime may write its last line after the Stop.
            let until = self.now() + CHAT_SETTLE_MS;
            if let Some(f) = self.chat.as_mut() {
                f.settle_until.get_or_insert(until);
            }
            // No transcript line will ever close a question now (R23).
            self.job
                .waiting
                .retain(|w| w.kind != xherd_core::job::WaitKind::Question);
            return;
        };
        self.chat = None;
        let (notice, text) = if self.job.ask_hold.is_some() {
            (NoticeKind::Ask, "A question is answered in a new session")
        } else if std::mem::take(&mut self.chat_resumed) {
            (NoticeKind::Resume, "The session was resumed")
        } else {
            (NoticeKind::NewSession, "A new session started")
        };
        self.chat = Some(self.new_chat_follow(&session));
        let body = ChatBody::Notice {
            notice,
            text: text.into(),
        };
        self.chat_emit(&session, vec![(body, None)]);
        self.chat_poll();
    }

    /// List the branch's commits since the job's base (slow: spawned, back
    /// as `WorkResult::BranchCommits`); with the files of those no recorded
    /// commit matches, so `on_branch_commits` can list them (R4). No base, no
    /// workdir or a git error: nothing is checked. It always reports back,
    /// even with no unknown commit, with which of the branch's shas the local
    /// `origin/<branch>` ref lacks (R1, R2, R3).
    fn check_branch_commits(&mut self) {
        let base = self
            .job
            .base
            .clone()
            .filter(|b| !b.is_empty() && !b.starts_with('-') && !b.contains(".."));
        let (Some(base), Ok(wd)) = (base, self.workdir()) else {
            return;
        };
        self.push_seq += 1;
        let seq = self.push_seq;
        let (tx, generation) = (self.tx.clone(), self.job.generation);
        let branch_name = self.job.branch.clone();
        let (git, recorded) = (self.env.git.clone(), self.job.commits.clone());
        tokio::spawn(async move {
            let branch = match git.branch_commits(&wd, &base).await {
                Ok(b) => b,
                Err(e) => {
                    tracing::debug!(error = %e, "branch commits not listed");
                    return;
                }
            };
            let mut found = Vec::new();
            for (sha, subject) in xherd_core::domain::unrecorded_commits(&recorded, &branch) {
                match git.commit_files(&wd, &sha).await {
                    Ok(files) => found.push(xherd_core::domain::BranchCommit {
                        sha,
                        subject,
                        files,
                    }),
                    Err(e) => {
                        tracing::debug!(error = %e, "files of a branch commit not read");
                        return;
                    }
                }
            }
            let (unpushed, push_known) = match git.unpushed(&wd, &branch_name).await {
                Ok(u) => (u, true),
                Err(e) => {
                    tracing::debug!(error = %e, "unpushed commits not listed");
                    (None, false)
                }
            };
            let on_branch = branch.into_iter().map(|(sha, _)| sha).collect();
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::BranchCommits {
                    on_branch,
                    found,
                    seq,
                    unpushed,
                    push_known,
                },
            });
        });
    }

    /// Record the branch's commits that xherd did not make or hear of
    /// (`domain::settle_branch_commits`): xherd's own shared-memory commits
    /// from before `Mnn` rows (found by their `memory-accepted` events) as
    /// `Mnn`, rebased or amended ones under their row with one
    /// `commit-rewritten` event each, the rest as held `Xnn` rows with one
    /// `outside-commit` event each and one notification (count and short
    /// shas only) (R4, R5, R6).
    async fn on_branch_commits(
        &mut self,
        on_branch: Vec<String>,
        found: Vec<xherd_core::domain::BranchCommit>,
        seq: u64,
        unpushed: Option<Vec<String>>,
        push_known: bool,
    ) {
        let mut changed = false;
        if !found.is_empty() {
            changed = self.settle_found(&on_branch, &found).await;
        }
        if seq > self.push_applied {
            // A failed read still moves the mark, so an older, slower result
            // cannot apply after it.
            self.push_applied = seq;
            if push_known {
                changed |= xherd_core::domain::apply_push_status(
                    &mut self.job.commits,
                    &on_branch,
                    unpushed.as_deref(),
                );
            }
        }
        if changed {
            self.commit(self.job.status).await;
        }
    }

    /// The settling of `on_branch_commits`, without the final save: whether
    /// the job changed.
    async fn settle_found(
        &mut self,
        on_branch: &[String],
        found: &[xherd_core::domain::BranchCommit],
    ) -> bool {
        use xherd_core::domain::Settled;
        let memory: Vec<String> = match self.env.store.events_of_kind("memory-accepted").await {
            Ok(events) => events
                .into_iter()
                .filter(|e| e.job_id == self.job.id)
                .filter_map(|e| Some(e.payload?["sha"].as_str()?.to_string()))
                .collect(),
            Err(e) => {
                tracing::warn!(agent = %self.job.name, error = %e, "memory commits not read");
                vec![]
            }
        };
        let settled = xherd_core::domain::settle_branch_commits(
            &mut self.job.commits,
            on_branch,
            found,
            &memory,
        );
        if settled.is_empty() {
            return false;
        }
        let mut shas = Vec::new();
        for s in settled {
            match s {
                Settled::Outside { id, sha } => {
                    self.log(None, "outside-commit", Some(json!({"id": id, "sha": sha})))
                        .await;
                    shas.push(sha.chars().take(7).collect::<String>());
                }
                Settled::Rewritten { id, from, sha } => {
                    self.log(
                        None,
                        "commit-rewritten",
                        Some(json!({"id": id, "from": from, "sha": sha})),
                    )
                    .await;
                }
                Settled::Memory { .. } => {}
            }
        }
        let n = shas.len();
        if n > 0 {
            let (s, was) = if n == 1 { ("", "was") } else { ("s", "were") };
            self.notify(
                "outside-commit",
                format!(
                    "{}: {n} commit{s} {was} made outside xherd ({})",
                    self.job.name,
                    shas.join(", ")
                ),
            );
        }
        true
    }

    /// Poll the pull request of a watching agent through the host plugin when
    /// `prPollMinutes` have passed (R-303; slow: spawned, back as `WorkDone`).
    /// Comments come with the rest of PR follow-up.
    fn poll_pr(&mut self) {
        let every = self.env.settings.get().pr_poll;
        let now = self.now();
        let due = self
            .job
            .pr_polled_at
            .is_none_or(|t| now - t >= every.as_millis() as i64);
        let (Some(host), Ok(wd), Some(url), true) = (
            self.host(),
            self.workdir(),
            self.job.pr_url.clone(),
            self.job.status == Status::Watching && !every.is_zero() && due,
        ) else {
            return;
        };
        // Set here so a slow host is not asked again by the next tick.
        self.job.pr_polled_at = Some(now);
        self.spawn_pr_poll(host, wd, url);
    }

    /// The user's check-now button (issue #131): the same snapshot, local
    /// mergeability, comments and `on_pr_poll` handling as the automatic
    /// poll (R2), with only `pr_url`, a workdir and a host required (R3).
    fn check_pr(&mut self) -> Result<(), ActionError> {
        let Some(url) = self.job.pr_url.clone() else {
            return Err(refuse(
                "no_pr",
                format!("{} has no pull request to check", self.job.name),
            ));
        };
        let (Some(host), Ok(wd)) = (self.host(), self.workdir()) else {
            return Err(refuse(
                "no_pr",
                format!(
                    "no host plugin to check the pull request of {}",
                    self.job.name
                ),
            ));
        };
        // Set here so a slow host is not asked twice and the next scheduled
        // poll waits a full interval from it.
        self.job.pr_polled_at = Some(self.now());
        self.spawn_pr_poll(host, wd, url);
        Ok(())
    }

    /// Ask the host for the PR snapshot and comments (slow: spawned, back as
    /// `WorkResult::PrPoll`, which `on_pr_poll` applies).
    fn spawn_pr_poll(&mut self, host: Arc<xherd_plugin::host::Host>, wd: PathBuf, url: String) {
        let (tx, generation) = (self.tx.clone(), self.job.generation);
        let (git, agent_base) = (self.env.git.clone(), self.job.base.clone());
        tokio::spawn(async move {
            let result = match host.pr_snapshot(&wd, &url).await {
                Ok(mut snap) => {
                    if snap.state == xherd_core::pr::PrState::Open
                        && snap.mergeable == xherd_core::pr::Mergeable::Unknown
                    {
                        snap.mergeable =
                            local_mergeable(&git, &wd, snap.base.as_deref(), agent_base.as_deref())
                                .await;
                    }
                    let comments = host
                        .pr_comments(&wd, &url)
                        .await
                        .map_err(|e| tracing::warn!(error = %e, "PR comments not read"))
                        .ok();
                    Ok((snap, comments))
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::PrPoll(result),
            });
        });
    }

    /// What a poll found: tell the user what is new (R-305) and finish the
    /// agent when the PR was merged or closed (R-307).
    async fn on_pr_poll(
        &mut self,
        snap: xherd_core::pr::Snapshot,
        comments: Option<Vec<xherd_core::pr::Comment>>,
    ) {
        use xherd_core::pr::{Event, PrState};
        let before = self.job.status;
        let name = self.job.name.clone();
        if before == Status::Watching && snap.state == PrState::Open {
            self.sync_pr_text(&snap).await;
        }
        for e in self.job.apply_pr(&snap) {
            let text = match e {
                Event::Finished(state) => {
                    self.job.fire(Trigger::PrFinished, self.now());
                    let what = if state == PrState::Merged {
                        "merged"
                    } else {
                        "closed"
                    };
                    self.log(None, "pr-finished", Some(json!({"state": what})))
                        .await;
                    format!("{name}: the pull request was {what}")
                }
                Event::CiFailing(names) => {
                    format!("{name}: checks are failing: {}", names.join(", "))
                }
                Event::CiPassingAgain => format!("{name}: all checks pass again"),
                Event::Conflict => format!("{name}: the pull request has a merge conflict"),
            };
            self.notify("pr", text);
        }
        if self.job.status == Status::Watching
            && let Some(all) = comments
        {
            let fresh = self.job.new_comments(&all);
            if !fresh.is_empty() {
                self.on_new_comments(fresh).await;
            }
        }
        self.commit(before).await;
    }

    /// `.xherd/spec/pr.md` of this job.
    fn pr_doc_path(&self) -> Option<PathBuf> {
        let wd = self.workdir().ok()?;
        Some(wd.join(xherd_flow::xap::SPEC_DIR).join("pr.md"))
    }

    /// Pull edits made on the host to the PR title and description into
    /// `pr.md` while the job watches an open PR (PR text sync). A local
    /// edit never gets overwritten: when both sides changed the user is told
    /// once. Events and notifications never carry the (untrusted) text.
    async fn sync_pr_text(&mut self, snap: &xherd_core::pr::Snapshot) {
        use xherd_core::pr::{Sync, norm_body, norm_title};
        let Some(path) = self.pr_doc_path() else {
            return;
        };
        let Ok(Some(bytes)) = xherd_core::runner::read_file(&path).await else {
            return;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return;
        };
        let Some(doc) = xherd_flow::pr_doc::fields(&text) else {
            return;
        };
        let before = (
            self.job.pr_title_sync.clone(),
            self.job.pr_body_sync.clone(),
        );
        // A title with a line break cannot be one `title:` line: not known.
        let host_title = snap
            .title
            .as_deref()
            .filter(|t| !t.contains(['\n', '\r']))
            .map(norm_title);
        let host_body = snap.body.as_deref().map(norm_body);
        let local_title = doc.title.as_deref().map(norm_title);
        let local_body = norm_body(&doc.body);
        let results = [
            (
                "title",
                self.job
                    .pr_title_sync
                    .sync(host_title.as_deref(), local_title.as_deref()),
            ),
            (
                "body",
                self.job
                    .pr_body_sync
                    .sync(host_body.as_deref(), Some(&local_body)),
            ),
        ];
        let mut new_text = Some(text.clone());
        let mut pulled = Vec::new();
        for (field, result) in results {
            match result {
                Sync::Write(v) => {
                    new_text = new_text.and_then(|t| match field {
                        "title" => xherd_flow::pr_doc::with_title(&t, &v),
                        _ => xherd_flow::pr_doc::with_body(&t, &v),
                    });
                    pulled.push(field);
                }
                Sync::Diverged => {
                    self.log(None, "pr-text-diverged", Some(json!({"field": field})))
                        .await;
                    let what = if field == "title" {
                        "title"
                    } else {
                        "description"
                    };
                    self.notify(
                        "pr",
                        format!(
                            "{}: the PR {what} was edited on the host and in pr.md; \
                             the next post replaces the host's edit",
                            self.job.name
                        ),
                    );
                }
                Sync::Nothing | Sync::Baseline => {}
            }
        }
        if pulled.is_empty() {
            return;
        }
        let written = match new_text {
            Some(t) => xherd_core::runner::write_file(&path, t.as_bytes(), None)
                .await
                .map_err(|e| e.to_string()),
            None => Err("pr.md would not read back".to_string()),
        };
        match written {
            Ok(()) => {
                for field in pulled {
                    self.log(None, "pr-text-pulled", Some(json!({"field": field})))
                        .await;
                }
            }
            Err(e) => {
                // Not pulled: the next poll tries again.
                (self.job.pr_title_sync, self.job.pr_body_sync) = before;
                tracing::warn!(agent = %self.job.name, error = %e, "pr.md not updated from the host");
                self.log(None, "pr-text-write-failed", Some(json!({"error": e})))
                    .await;
            }
        }
    }

    /// The text of `pr.md` is what the host has now (the agent just posted
    /// it, or the PR was found): remember it as what both sides agree on.
    /// A `pr.md` without `title:` leaves the title baseline unknown. Returns
    /// whether the job changed.
    async fn seed_pr_baselines(&mut self) -> bool {
        use xherd_core::pr::{TextSync, norm_body, norm_title};
        let Some(path) = self.pr_doc_path() else {
            return false;
        };
        let Ok(Some(bytes)) = xherd_core::runner::read_file(&path).await else {
            return false;
        };
        let Some(doc) = String::from_utf8(bytes)
            .ok()
            .and_then(|t| xherd_flow::pr_doc::fields(&t))
        else {
            return false;
        };
        let (title, body) = (
            self.job.pr_title_sync.clone(),
            self.job.pr_body_sync.clone(),
        );
        self.job.pr_title_sync = TextSync::default();
        if let Some(t) = &doc.title {
            self.job.pr_title_sync.seed(&norm_title(t));
        }
        self.job.pr_body_sync.seed(&norm_body(&doc.body));
        self.job.pr_title_sync != title || self.job.pr_body_sync != body
    }

    /// New comments on the pull request (R-304): save them for the agent in
    /// `pr-comments.json` (each body in an untrusted block, R-1201) and queue
    /// it with the pack's PR review command, in a fresh session. Without a
    /// flow (flow `none`) the user is only told.
    async fn on_new_comments(&mut self, fresh: Vec<xherd_core::pr::Comment>) {
        let n = fresh.len();
        let name = self.job.name.clone();
        let written = self.write_pr_comments(&fresh);
        let command = self.pack_command("prReview");
        if let Err(e) = &written {
            // Not handled: they are new again at the next poll.
            self.job
                .pr_comments_seen
                .retain(|id| !fresh.iter().any(|c| &c.id == id));
            tracing::warn!(agent = %name, error = %e, "pr-comments.json not written");
            return;
        }
        self.log(None, "pr-comments", Some(json!({"count": n})))
            .await;
        let s = if n == 1 { "" } else { "s" };
        match command {
            Some(cmd) => {
                self.job.next_prompt = Some(cmd);
                self.job.fire(Trigger::PrComments, self.now());
                self.notify(
                    "pr-comments",
                    format!("{name}: {n} new PR comment{s}; the agent will triage them"),
                );
            }
            None => self.notify("pr-comments", format!("{name}: {n} new PR comment{s}")),
        }
    }

    /// `.xherd/spec/pr-comments.json`: `{"comments": [...]}` with every body
    /// wrapped as untrusted data. Replaced each time: the agent is queued
    /// right after, and polling resumes only when it is watching again.
    fn write_pr_comments(&self, fresh: &[xherd_core::pr::Comment]) -> Result<(), String> {
        let dir = self
            .workdir()
            .map_err(|e| e.message)?
            .join(xherd_flow::xap::SPEC_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        crate::pr_round::start_round(self.workdir().map_err(|e| e.message)?.as_path(), fresh)?;
        let comments: Vec<_> = fresh
            .iter()
            .map(|c| {
                let mut c = c.clone();
                c.body =
                    xherd_core::untrusted::wrap(&format!("PR comment by {}", c.author), &c.body);
                c
            })
            .collect();
        let text = serde_json::to_string_pretty(&json!({"comments": comments}))
            .map_err(|e| e.to_string())?;
        xherd_core::paths::write_atomic(&dir.join("pr-comments.json"), text.as_bytes(), None)
            .map_err(|e| e.to_string())
    }

    /// Add a measurement to the agent and the day's total, then check the
    /// budgets (R-1205): a notification at 80 %, a pause at 100 % (this is the
    /// agent's stop, so "at its next stop" is now).
    async fn on_usage(&mut self, session: &str, tokens: u64) {
        use xherd_core::usage::{Level, day, level};
        let delta = self.job.record_usage(session, tokens);
        let today = day(self.now());
        if delta > 0
            && let Err(e) = self.env.store.add_usage("all", &today, delta).await
        {
            tracing::warn!(agent = %self.job.name, %e, "usage not stored");
        }
        // Recorded per job, by name, for the usage page.
        if delta > 0
            && let Err(e) = self
                .env
                .store
                .add_usage(&format!("job:{}", self.job.name), &today, delta)
                .await
        {
            tracing::warn!(agent = %self.job.name, %e, "job usage not stored");
        }
        // Recorded per saved agent (R24), shown but not enforced.
        if delta > 0
            && let Some(a) = self.job.agent()
            && let Err(e) = self
                .env
                .store
                .add_usage(&format!("agent:{}", a.id), &today, delta)
                .await
        {
            tracing::warn!(agent = %self.job.name, %e, "agent usage not stored");
        }
        let daily = self.env.store.usage("all", &today).await.unwrap_or(0);
        let s = self.env.settings.get();
        let agent_budget = self.guardrails(&s).await.job_token_budget;
        let checks = [
            ("agent", self.job.tokens_total(), agent_budget),
            ("daily", daily, s.daily_token_budget),
        ];
        let before = self.job.status;
        let hit = checks
            .iter()
            .find(|(_, used, budget)| level(*used, *budget) == Level::Exceeded);
        if let Some((scope, used, budget)) = hit {
            if next_status(self.job.status, Trigger::Pause).is_some() {
                self.end_session().await;
                self.job.fire(Trigger::Pause, self.now());
                self.log(
                    None,
                    "budget-exhausted",
                    Some(json!({"scope": scope, "used": used, "budget": budget})),
                )
                .await;
                self.notify(
                    "budget",
                    format!(
                        "{} paused: the {scope} token budget is used up ({used} of {budget})",
                        self.job.name
                    ),
                );
            }
        } else if !self.job.budget_warned
            && let Some((scope, used, budget)) = checks
                .iter()
                .find(|(_, used, budget)| level(*used, *budget) == Level::Warn)
        {
            self.job.budget_warned = true;
            self.notify(
                "budget",
                format!(
                    "{}: 80% of the {scope} token budget is used ({used} of {budget})",
                    self.job.name
                ),
            );
        }
        self.commit(before).await;
    }

    /// After ship (R-301): an agent following a flow that stopped with its PR
    /// open and nothing waiting on the user ends its session and watches the
    /// PR. Without a declared PR, a stop in the ship stage asks the host
    /// plugin for the branch's PR (R-302). Flow `none` keeps its session (no
    /// ship stage).
    ///
    /// Only a stop where the flow's work is over counts: the ship or a PR
    /// stage, or the implement stage with every task done (the end of
    /// `pr-apply`). An agent sent back to an earlier stage after the PR
    /// opened (a new review, say) keeps its session: a stop there means
    /// the turn ended, not the work (it may wait on a background task).
    async fn after_ship(&mut self) {
        if self.job.status != Status::Idle || self.job.gate.is_some() || self.job.pack.is_none() {
            return;
        }
        use xherd_core::domain::Role;
        let pack = self.job.pack.as_ref().and_then(|p| self.env.packs.get(p));
        let role = self
            .job
            .stage
            .as_deref()
            .and_then(|s| self.stage_role(pack, s));
        if self.job.pr_url.is_none() {
            // R9: no `origin` means no PR to look for, and the job page
            // offers a remote or a local finish instead.
            if role == Some(Role::Ship) && !self.job.no_origin {
                self.find_pr();
            }
            return;
        }
        let over = match role {
            Some(Role::Ship | Role::Pr) => true,
            Some(Role::Implement) => self.job.tasks.iter().all(|t| t.status == TaskStatus::Done),
            _ => false,
        };
        if !over {
            return;
        }
        let before = self.job.status;
        self.end_session().await;
        self.job.fire(Trigger::Watch, self.now());
        self.log(None, "watching", Some(json!({"pr": self.job.pr_url})))
            .await;
        self.commit(before).await;
    }

    /// Look the branch's PR up through the host plugin (slow: spawned, back
    /// as `WorkDone`). Only in the ship stage, where the agent opens it
    /// (`after_ship` checks).
    fn find_pr(&self) {
        let Ok(wd) = self.workdir() else {
            return;
        };
        let (tx, generation, branch) = (
            self.tx.clone(),
            self.job.generation,
            self.job.branch.clone(),
        );
        let settings = self.env.settings.get();
        let hosts = self.env.hosts.clone();
        let secrets = self.env.secrets.clone();
        tokio::spawn(async move {
            let remote = origin_host(&wd).await;
            let Some(host) = pick_host(
                &hosts,
                &settings.git_hosts,
                &settings.disabled_plugins,
                remote.as_deref(),
            )
            .map(|h| with_git_token(h, remote.as_deref(), &settings.git_hosts, &secrets)) else {
                return;
            };
            let result = host
                .pr_for_branch(&wd, &branch)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::PrLookup(result),
            });
        });
    }

    /// The session is ready: type the command it was started for (the flow's
    /// start command, or the next command after approving a parked agent;
    /// R-005d, R-028). It is cleared once Claude accepts a prompt (the
    /// `user-prompt-submit` ack), so later session starts (`/clear`, resume)
    /// do not repeat it, while a start that loses the typed text does.
    /// Enters needed to submit `cmd`: the pack's `slashEnters` for its own
    /// commands, else one.
    fn enters_for(&self, cmd: &str) -> u32 {
        let runtime = self.runtime_name();
        self.job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .and_then(|p| p.install.get(runtime))
            .filter(|i| cmd.starts_with(&i.prefix))
            .map_or(1, |i| i.slash_enters)
    }

    async fn send_first_prompt(&mut self) {
        let Some(cmd) = self.job.next_prompt.clone() else {
            return;
        };
        let enters = self.enters_for(&cmd);
        let before = self.job.status;
        match self.send(&cmd, enters).await {
            Ok(()) => {
                self.first_unacked = true;
                self.log(None, "first-prompt", Some(json!({"text": cmd})))
                    .await;
                self.commit(before).await;
            }
            Err(e) => {
                self.log(
                    None,
                    "first-prompt-failed",
                    Some(json!({"text": cmd, "error": e.message})),
                )
                .await;
                self.notify(
                    "delivery",
                    format!("{}: could not send {cmd:?}: {}", self.job.name, e.message),
                );
            }
        }
    }

    // ---- XAP -------------------------------------------------------------------

    /// Validate and apply one XAP call (design §6.5). Accepted calls are logged
    /// as `xap.<cmd>` under the call id, which also de-duplicates replays.
    async fn on_xap(&mut self, mut call: XapCall) -> Result<Value, Refusal> {
        if !self.job.status.is_live() {
            return Err(refusal(
                "not_live",
                format!("{} is {}", self.job.name, self.job.status),
            ));
        }
        if self.env.store.event_exists(&call.id).await.unwrap_or(false) {
            return Ok(json!({
                "changed": false,
                "duplicate": true,
                "reason": "this call was already applied",
            }));
        }
        // Actions are not flow work (R7): handled before the flow checks.
        if matches!(
            call.cmd,
            XapCmd::ActionAdd { .. }
                | XapCmd::ActionRm { .. }
                | XapCmd::ActionLs { .. }
                | XapCmd::ActionLog { .. }
        ) {
            return self.on_action_xap(&call).await;
        }
        self.commit_tripwires(&mut call.cmd).await;
        let packs = self.env.packs.clone();
        let pack = self.job.pack.as_deref().and_then(|p| packs.get(p));
        self.review_hold(&mut call.cmd, pack)?;
        self.pr_review_check(&call.cmd)?;
        // A sync carrying edits to an approved task list re-opens its gate at
        // once (R-107), so a wider scope never reaches a commit unapproved
        // (R-116); with another gate open it waits for that one.
        let reopen =
            matches!(call.cmd, XapCmd::TasksSync { .. }) && self.approved_tasks_edited(pack).await;
        if reopen && self.job.gate.is_some() {
            return Err(refusal(
                "tasks_approved",
                format!(
                    "{} was approved and has changed, so it needs the user's approval again; \
                     wait until the open gate is decided, then sync",
                    self.tasks_file()
                ),
            ));
        }
        let obs = self.observe(pack, &call.cmd).await?;
        let (before, now) = (self.job.status, self.now());
        let mut changed = xherd_flow::xap::apply(&mut self.job, pack, &call.cmd, obs, now)?;
        if reopen {
            self.infer_gate().await;
            changed |= self.job.gate.is_some();
        }
        if let XapCmd::IssueAdd { .. } = &call.cmd {
            self.append_issue(&call)
                .map_err(|e| refusal("internal", format!("issue ledger: {e}")))?;
        }
        let args = serde_json::to_value(&call.cmd)
            .map(|v| v["args"].clone())
            .unwrap_or(Value::Null);
        self.log(
            Some(call.id.clone()),
            &format!("xap.{}", call.cmd.name()),
            Some(json!({"args": args, "changed": changed})),
        )
        .await;
        self.write_progress(&call.cmd);
        let seeded = matches!(call.cmd, XapCmd::PrOpened { .. }) && self.seed_pr_baselines().await;
        if let XapCmd::StageEnter { stage, .. } = &call.cmd
            && self.stage_role(pack, stage) == Some(xherd_core::domain::Role::Ship)
        {
            self.fetch_templates();
            self.write_user_notes().await;
        }
        // R8: flow work after an Ask ends its hold.
        let hold_ended = call.cmd.is_flow_work() && self.job.ask_hold.take().is_some();
        if hold_ended {
            self.log(None, "ask-hold-ended", Some(json!({"by": call.cmd.name()})))
                .await;
        }
        if changed || hold_ended || seeded {
            self.commit(before).await;
        }
        let reason = (!changed)
            .then(|| xherd_flow::xap::no_change_reason(&call.cmd))
            .flatten();
        let mut answer =
            json!({"changed": changed, "stage": self.job.stage, "gate": self.job.gate});
        if let Some(r) = reason {
            answer["reason"] = r.into();
        }
        Ok(answer)
    }

    /// `triage.pick` (R3–R7, R9): the agent of an `auto` job names the flow.
    /// Under `ask` the user confirms at a `FlowPick` gate; otherwise the switch
    /// waits for the agent's stop (`apply_pending_switch`). Without a plan
    /// (the daemon could not resolve the flow's agents) the user decides.
    async fn on_pick(&mut self, call: XapCall, plan: Option<FlowPlan>) -> Result<Value, Refusal> {
        use xherd_core::new::{FLOW_AUTO, FLOW_NONE};
        let XapCmd::TriagePick { flow, pack, reason } = &call.cmd else {
            return Err(refusal("internal", "not a triage call"));
        };
        if !self.job.status.is_live() {
            return Err(refusal(
                "not_live",
                format!("{} is {}", self.job.name, self.job.status),
            ));
        }
        if self.env.store.event_exists(&call.id).await.unwrap_or(false) {
            return Ok(json!({
                "changed": false,
                "duplicate": true,
                "reason": "this call was already applied",
            }));
        }
        let builtin = self.job.pack.as_deref() == Some(xherd_flow::BUILTIN);
        if !builtin || self.job.flow.as_deref() != Some(FLOW_AUTO) {
            return Err(refusal(
                "not_triage",
                format!("{} does not run the auto flow", self.job.name),
            ));
        }
        let pack_name = pack.as_deref().unwrap_or(xherd_flow::BUILTIN).to_string();
        let off = self.env.settings.get().disabled_plugins.clone();
        let known = self.env.pack_gate.selectable(&pack_name, &off)
            && self.env.packs.get(&pack_name).is_some_and(|p| {
                p.flow(flow).is_some() && p.install.contains_key(self.runtime_name())
            });
        if !known || flow == FLOW_AUTO || flow == FLOW_NONE {
            return Err(refusal(
                "unknown_flow",
                format!(
                    "{pack_name} has no flow {flow} to pick: see the Triage list in instructions.md"
                ),
            ));
        }
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(refusal(
                "reason_missing",
                "say why this flow fits: --reason \"...\"",
            ));
        }
        let before = self.job.status;
        // A repeat is a no-op only while its switch or gate is alive; after
        // a restart both are gone and the pick is made again.
        let same = (self.pending_switch.is_some()
            || matches!(self.job.gate, Some(Gate::FlowPick { .. })))
            && self
                .job
                .triage
                .as_ref()
                .is_some_and(|t| t.pack == pack_name && &t.flow == flow);
        if !same {
            self.job.triage = Some(xherd_core::job::TriagePick {
                pack: pack_name.clone(),
                flow: flow.clone(),
                reason: reason.to_string(),
                by: xherd_core::job::PickedBy::Agent,
            });
            self.pending_switch = None;
            self.job.gate = None;
            let plan = plan.filter(|_| self.job.autonomy != xherd_core::autonomy::Autonomy::Ask);
            match plan {
                Some(plan) => {
                    self.pending_switch = Some(PendingSwitch {
                        pack: pack_name.clone(),
                        flow: flow.clone(),
                        reason: reason.to_string(),
                        plan,
                    });
                }
                None => {
                    self.job.gate = Some(Gate::FlowPick {
                        pack: pack_name.clone(),
                        flow: flow.clone(),
                        reason: reason.to_string(),
                    });
                }
            }
            self.job.generation += 1;
        }
        self.log(
            Some(call.id.clone()),
            "xap.triage.pick",
            Some(json!({"args": {"flow": flow, "pack": pack_name}, "changed": !same})),
        )
        .await;
        if !same {
            self.log(
                None,
                "triage-picked",
                Some(json!({"pack": pack_name, "flow": flow, "by": "agent", "reason": reason})),
            )
            .await;
            self.commit(before).await;
        }
        let mut answer = json!({"changed": !same, "stage": self.job.stage, "gate": self.job.gate});
        if same {
            answer["reason"] = format!("{flow} is already picked").into();
        }
        Ok(answer)
    }

    /// Apply the flow triage picked now that the agent stopped (R5). True
    /// when the job moved: the new session's first command is queued.
    async fn apply_pending_switch(&mut self) -> bool {
        let Some(p) = self.pending_switch.take() else {
            return false;
        };
        let before = self.job.status;
        let packs = self.env.packs.clone();
        let Some(pack) = packs.get(&p.pack) else {
            return false;
        };
        let Some(flow) = pack.flow(&p.flow) else {
            return false;
        };
        let Some(stage) = flow.stages.first().map(|s| s.id.clone()) else {
            return false;
        };
        let key = self.job.ticket_ref().to_string();
        let note = triage_note(&p.reason);
        let command = match pack.command(
            self.runtime_name(),
            &flow.start,
            &[("key", &key), ("prompt", &note), ("commit", "")],
        ) {
            Ok(c) => c.trim_end().to_string(),
            Err(e) => {
                // The user can still choose: show the pick at a gate.
                tracing::warn!(agent = %self.job.name, %e, "triage start command");
                self.job.gate = Some(Gate::FlowPick {
                    pack: p.pack,
                    flow: p.flow,
                    reason: p.reason,
                });
                self.job.generation += 1;
                self.commit(before).await;
                return false;
            }
        };
        self.job.pack = Some(p.pack.clone());
        self.switch_flow(
            &p.flow,
            &stage,
            command,
            &p.plan.stage_agents,
            &p.plan.fresh_checks,
            &p.plan.agents,
            "triage chose another flow",
        )
        .await;
        self.commit(before).await;
        true
    }

    /// `action.add|rm|ls|log` (R1–R7, R17): the job's own list of actions.
    /// Running, stopping and approving are the user's, never an XAP call.
    async fn on_action_xap(&mut self, call: &XapCall) -> Result<Value, Refusal> {
        use xherd_core::action::{self, ActionDef, ActionState};
        let settings = self.env.settings.get();
        if !settings.job_actions {
            return Err(refusal("actions_off", "job actions are switched off"));
        }
        let before = self.job.status;
        let (changed, text) = match &call.cmd {
            XapCmd::ActionAdd {
                id,
                label,
                run,
                kind,
                cwd,
                description,
                icon,
            } => {
                let wd = self.workdir()?;
                let mut def = ActionDef {
                    id: id.clone(),
                    label: label.clone(),
                    description: description.clone().unwrap_or_default(),
                    run: run.clone(),
                    cwd: cwd.clone().unwrap_or_default(),
                    kind: kind.unwrap_or_default(),
                    icon: icon.clone().unwrap_or_default(),
                };
                action::check_def(&mut def)?;
                cwd_inside(&wd, &def.cwd)?;
                let replaced = self.job.actions.iter().any(|a| a.def.id == def.id);
                let changed =
                    action::add(&mut self.job, def.clone(), settings.max_actions_per_job)?;
                if changed {
                    let p = json!({"id": def.id, "label": def.label, "run": def.run,
                        "cwd": def.cwd, "kind": def.kind, "replaced": replaced});
                    self.log(Some(call.id.clone()), "xap.action.add", Some(p))
                        .await;
                }
                (changed, None)
            }
            XapCmd::ActionRm { id } => {
                let gone = action::remove(&mut self.job, id)?;
                if matches!(&gone.last, Some(r) if r.state == ActionState::Running) {
                    let session = action::session_name(&self.job.name, id);
                    if let Err(e) = self.env.driver.stop_session(&session).await {
                        tracing::warn!(job = %self.job.name, %session, "{}", e);
                    }
                }
                self.log(
                    Some(call.id.clone()),
                    "xap.action.rm",
                    Some(json!({"id": id})),
                )
                .await;
                (true, None)
            }
            XapCmd::ActionLs {} => (false, Some(action::ls_text(&self.job))),
            XapCmd::ActionLog { id } => {
                let a = self
                    .job
                    .actions
                    .iter()
                    .find(|a| a.def.id == *id)
                    .ok_or_else(|| refusal("action_unknown", format!("no action `{id}`")))?;
                let state = match &a.last {
                    None => "never run".to_string(),
                    Some(r) => {
                        let s = serde_json::to_value(r.state)
                            .ok()
                            .and_then(|v| v.as_str().map(String::from))
                            .unwrap_or_default();
                        match r.exit {
                            Some(c) => format!("{s}, exit code {c}"),
                            None => s,
                        }
                    }
                };
                let body = crate::actions::read_log(
                    &self.env.paths,
                    &self.job.id,
                    id,
                    crate::actions::MAX_READ_BYTES,
                )
                .unwrap_or_default();
                let wrapped = xherd_core::untrusted::wrap(&format!("action {id} output"), &body);
                (false, Some(format!("{id}: {state}\n{wrapped}")))
            }
            _ => return Err(refusal("internal", "not an action call")),
        };
        if changed {
            self.commit(before).await;
        }
        let reason = (!changed && text.is_none())
            .then(|| xherd_flow::xap::no_change_reason(&call.cmd))
            .flatten();
        let mut answer = json!({"changed": changed, "text": text});
        if let Some(r) = reason {
            answer["reason"] = r.into();
        }
        Ok(answer)
    }

    /// Approving the `pr-review` gate (R-306): settle one decision per comment
    /// (the user's over the agent's), post the replies decided `reply` through
    /// the host with xherd's marker, remembering each so a retry never posts
    /// twice, and write the final decisions for `pr-apply`. A failed post
    /// refuses the approval: nothing else changes. Inline, like
    /// `commit_for_user`: the user waits for the answer.
    async fn publish_pr_decisions(&self, wd: &Path) -> Result<(), ActionError> {
        use xherd_core::pr::{Decision, MARKER};
        let comments = crate::pr_round::load_comments(wd);
        if comments.is_empty() {
            // No round of comments (an agent started the stage by itself).
            return Ok(());
        }
        let proposals = crate::pr_round::load_proposals(wd).map_err(|e| refuse("doc_schema", e))?;
        let mut state = crate::pr_round::load_overrides(wd);
        let verdicts = xherd_core::pr::decide(&comments, &proposals, &state.overrides)
            .map_err(|e| refuse("pr_decisions", e))?;
        for v in verdicts.iter().filter(|v| v.decision == Decision::Reply) {
            if state.posted.contains(&v.id) {
                continue;
            }
            let (Some(host), Some(url)) = (self.host(), self.job.pr_url.clone()) else {
                return Err(refuse(
                    "no_host",
                    "no host plugin or pull request to reply on",
                ));
            };
            let body = format!(
                "{}\n\n{MARKER}",
                v.reply.as_deref().unwrap_or_default().trim()
            );
            host.pr_reply(wd, &url, &v.id, &body)
                .await
                .map_err(|e| refuse("reply_failed", format!("reply to {}: {e}", v.id)))?;
            state.posted.push(v.id.clone());
            crate::pr_round::save_overrides(wd, &state).map_err(|e| refuse("io", e))?;
        }
        crate::pr_round::write_decisions(wd, &verdicts, &state.posted).map_err(|e| refuse("io", e))
    }

    /// `gate open pr-review` (R-306): `pr-review.md` must decide every comment
    /// of the round, in the format, with a text for each reply (`doc_schema`
    /// otherwise), so the user is never shown an incomplete plan.
    fn pr_review_check(&self, cmd: &XapCmd) -> Result<(), Refusal> {
        let XapCmd::GateOpen { stage, .. } = cmd else {
            return Ok(());
        };
        if stage != xherd_flow::pr_review::STAGE {
            return Ok(());
        }
        let wd = self.workdir()?;
        let proposals = crate::pr_round::load_proposals(&wd)
            .map_err(|e| xherd_core::xap::refuse("doc_schema", e))?;
        let comments = crate::pr_round::load_comments(&wd);
        if comments.is_empty() {
            return Ok(());
        }
        xherd_core::pr::decide(&comments, &proposals, &Default::default())
            .map(|_| ())
            .map_err(|e| xherd_core::xap::refuse("doc_schema", format!("pr-review.md: {e}")))
    }

    fn stage_role(
        &self,
        pack: Option<&xherd_flow::Pack>,
        stage: &str,
    ) -> Option<xherd_core::domain::Role> {
        pack.zip(self.job.flow.as_deref())
            .and_then(|(p, f)| p.flow(f))
            .and_then(|f| f.stage(stage))
            .map(|s| s.role)
    }

    /// The repository's pull-request templates through the host plugin
    /// (R-153; spawned, back as `WorkDone`), for the `ship` prompt.
    fn fetch_templates(&self) {
        let Ok(wd) = self.workdir() else {
            return;
        };
        let (tx, generation) = (self.tx.clone(), self.job.generation);
        let settings = self.env.settings.get();
        let hosts = self.env.hosts.clone();
        let secrets = self.env.secrets.clone();
        tokio::spawn(async move {
            let remote = origin_host(&wd).await;
            let Some(host) = pick_host(
                &hosts,
                &settings.git_hosts,
                &settings.disabled_plugins,
                remote.as_deref(),
            )
            .map(|h| with_git_token(h, remote.as_deref(), &settings.git_hosts, &secrets)) else {
                return;
            };
            let result = host.pr_template(&wd).await.map_err(|e| e.to_string());
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::PrTemplates(result),
            });
        });
    }

    /// Review gate (R-114, R-120): `review.md` must have well-formed findings
    /// (`doc_schema` otherwise); the gate is held for a human while major or
    /// blocker findings are not fixed, review-sourced tasks are open, or the
    /// review→fix loop ran past `maxReviewLoops`.
    fn review_hold(
        &self,
        cmd: &mut XapCmd,
        pack: Option<&xherd_flow::Pack>,
    ) -> Result<(), Refusal> {
        use xherd_core::domain::{Role, TaskSource, TaskStatus};
        let XapCmd::GateOpen {
            stage, needs_human, ..
        } = cmd
        else {
            return Ok(());
        };
        let is_review = pack
            .zip(self.job.flow.as_deref())
            .and_then(|(p, f)| p.flow(f))
            .and_then(|f| f.stage(stage))
            .is_some_and(|s| s.role == Role::Review);
        if !is_review {
            return Ok(());
        }
        // Without a review.md the gate refuses on its own (`doc_missing`).
        let path = self
            .workdir()?
            .join(xherd_flow::xap::SPEC_DIR)
            .join("review.md");
        let findings = match std::fs::read_to_string(path) {
            Ok(text) => xherd_flow::review::parse(&text)
                .map_err(|e| xherd_core::xap::refuse("doc_schema", e))?,
            Err(_) => Vec::new(),
        };
        let open_findings: Vec<String> =
            xherd_flow::review::open_findings(&findings, &self.job.tasks)
                .iter()
                .map(|f| format!("{} ({})", f.id, f.severity.label()))
                .collect();
        let open: Vec<&str> = self
            .job
            .tasks
            .iter()
            .filter(|t| t.source == TaskSource::Review && t.status != TaskStatus::Done)
            .map(|t| t.id.as_str())
            .collect();
        let max = self.env.settings.get().max_review_loops;
        if let Some(why) =
            xherd_core::tripwire::review_summary(&open_findings, &open, self.job.review_rounds, max)
        {
            *needs_human = Some(match needs_human.take() {
                Some(own) => format!("{own}; {why}"),
                None => why,
            });
        }
        Ok(())
    }

    /// Tripwires on a commit proposal: secret (R-117), sensitive paths and diff size (R-115). Any hit holds it for a human (`needs_human`,
    /// masked). Reads the diff only; a failing git skips the diff checks.
    async fn commit_tripwires(&self, cmd: &mut XapCmd) {
        let XapCmd::CommitPropose {
            files, needs_human, ..
        } = cmd
        else {
            return;
        };
        use xherd_core::tripwire as tw;
        let mut hits = Vec::new();
        let st = self.env.settings.get();
        // The profile's values replace the global ones (R-115).
        let profile = self.profile().await;
        let guard = self.guardrails(&st).await;
        let (sensitive, max_lines) = (&guard.sensitive_paths, guard.max_diff_lines);
        hits.extend(tw::sensitive_summary(files, sensitive));
        if let Ok(wd) = self.workdir() {
            // A merge commit (#139, R16): a human checks how the conflicts
            // were resolved, so autonomy never approves it.
            if self.env.git.merge_in_progress(&wd).await {
                hits.push("merges the base branch: check the conflict resolution".to_string());
            }
            // A quick job's hold also says what to do about it (R4).
            let size_hint = if self.job.flow.as_deref() == Some(xherd_core::new::FLOW_QUICK) {
                "; a change this size may need the plan or feature flow: promote the job"
            } else {
                ""
            };
            match self.diff_tripwires(&wd, files, max_lines, size_hint).await {
                Ok(found) => hits.extend(found),
                Err(e) => {
                    tracing::debug!(agent = %self.job.name, %e, "commit tripwires: no diff");
                }
            }
            // Lint first: it is the faster of the two.
            for (label, cmd) in [
                (
                    "lint",
                    profile.as_ref().and_then(|p| p.lint_command.as_deref()),
                ),
                (
                    "test",
                    profile.as_ref().and_then(|p| p.test_command.as_deref()),
                ),
            ] {
                if let Some(cmd) = cmd {
                    hits.extend(self.run_command_tripwire(&wd, label, cmd).await);
                }
            }
        }
        if !hits.is_empty() {
            let why = hits.join("; ");
            *needs_human = Some(match needs_human.take() {
                Some(own) => format!("{own}; {why}"),
                None => why,
            });
        }
    }

    /// The tripwires that read the diff of `files` (R-115, R-117): secrets
    /// (masked), size (`size_hint` ends that message) and files too large to
    /// be read.
    async fn diff_tripwires(
        &self,
        wd: &Path,
        files: &[String],
        max_lines: usize,
        size_hint: &str,
    ) -> Result<Vec<String>, xherd_git::GitError> {
        use xherd_core::tripwire as tw;
        let diff = self.env.git.diff_proposed(wd, files).await?;
        let mut hits: Vec<String> = tw::summary(&tw::scan_diff(&diff)).into_iter().collect();
        hits.extend(tw::size_summary(&diff, max_lines).map(|s| format!("{s}{size_hint}")));
        // A file too large to read was not scanned: a human looks.
        hits.extend(
            diff.lines()
                .filter_map(|l| l.strip_prefix(xherd_git::TOO_LARGE))
                .map(|t| format!("not checked for secrets: {t}")),
        );
        Ok(hits)
    }

    /// The limits this job runs under: the profile's (else the global
    /// ones), tightened by its saved agent's (R13).
    async fn guardrails(&self, st: &ActorSettings) -> xherd_core::resolve::Guardrails {
        xherd_core::resolve::guardrails(
            &xherd_core::resolve::Guardrails {
                sensitive_paths: st.sensitive_paths.clone(),
                max_diff_lines: st.max_diff_lines,
                job_token_budget: st.job_token_budget,
            },
            self.profile().await.as_ref(),
            self.job.agent(),
            &self.job.agents,
        )
    }

    /// The profile the agent was created on, read at each use so a change in
    /// Settings applies at once; `None` when unset or deleted.
    async fn profile(&self) -> Option<xherd_core::profile::Profile> {
        self.read_profile().await.ok().flatten()
    }

    /// `profile`, telling a store that cannot be read from no profile.
    async fn read_profile(
        &self,
    ) -> Result<Option<xherd_core::profile::Profile>, xherd_store::StoreError> {
        let Some(id) = self.job.profile.as_deref() else {
            return Ok(None);
        };
        let all = self.env.store.list_profiles().await?;
        Ok(all.into_iter().find(|p| p.id == id))
    }

    /// The profile's test or lint command (R-115), run in the worktree like a task's
    /// `verify:` (inline, as the agents' user): a failure or timeout holds the
    /// commit. Only the exit status is reported, never the output.
    async fn run_command_tripwire(&self, wd: &Path, label: &str, command: &str) -> Option<String> {
        let out = xherd_core::exec::run(
            xherd_core::exec::Cmd::new(["sh", "-c", command])
                .cwd(wd)
                .timeout(self.env.settings.get().verify_timeout)
                .as_agent(),
        )
        .await;
        match out {
            Ok(o) if o.timed_out => Some(format!("{label} command `{command}` timed out")),
            Ok(o) if o.code != Some(0) => Some(format!(
                "{label} command `{command}` failed (exit {})",
                o.code.map_or("?".into(), |c| c.to_string())
            )),
            Ok(_) => None,
            Err(e) => Some(format!("{label} command `{command}` did not run: {e}")),
        }
    }

    /// Write the progress lines xherd owns (D11) into the flow's task document
    /// or `commits.md`
    /// after a task or commit call succeeded. A missing file or entry is
    /// skipped; this never fails the call.
    fn write_progress(&self, cmd: &XapCmd) {
        match cmd {
            XapCmd::TaskStart { id }
            | XapCmd::TaskDone { id, .. }
            | XapCmd::TaskBlock { id, .. } => {
                let Some(t) = self.job.tasks.iter().find(|t| &t.id == id) else {
                    return;
                };
                let evidence = (t.status == TaskStatus::Done)
                    .then_some(t.evidence.as_deref())
                    .flatten();
                self.edit_spec_file(&self.tasks_file(), |text| {
                    xherd_flow::progress::set_task(text, id, t.status, evidence)
                });
            }
            XapCmd::CommitPropose { id, .. }
            | XapCmd::CommitDone { id, .. }
            | XapCmd::CommitDrop { id, .. } => self.write_commit_progress(id),
            _ => {}
        }
    }

    /// The document that holds the tasks of the job's flow.
    fn tasks_file(&self) -> String {
        let flow = self.job.flow.as_deref().unwrap_or_default();
        self.job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .and_then(|p| p.flow(flow))
            .map_or("tasks.md", |f| f.tasks_file())
            .to_string()
    }

    /// `status:` and `sha:` of a commit entry in `commits.md`.
    fn write_commit_progress(&self, id: &str) {
        let Some(c) = self.job.commits.iter().find(|c| c.id == id) else {
            return;
        };
        let status = match c.status {
            CommitStatus::Proposed | CommitStatus::Approved => "proposed",
            CommitStatus::Done => "done",
            CommitStatus::Dropped => "dropped",
        };
        let sha = c.sha.as_deref().unwrap_or("");
        self.edit_spec_file("commits.md", |text| {
            xherd_flow::progress::set_commit(text, id, status, sha)
        });
    }

    fn edit_spec_file(&self, name: &str, edit: impl FnOnce(&str) -> Option<String>) {
        let Ok(wd) = self.workdir() else { return };
        let path = wd.join(xherd_flow::xap::SPEC_DIR).join(name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            tracing::debug!(agent = %self.job.name, name, "no file for progress lines");
            return;
        };
        match edit(&text) {
            Some(new) if new != text => {
                if let Err(e) = xherd_core::paths::write_atomic(&path, new.as_bytes(), None) {
                    tracing::warn!(agent = %self.job.name, name, %e, "progress lines not written");
                }
            }
            Some(_) => {}
            None => {
                tracing::debug!(agent = %self.job.name, name, "entry not found for progress lines")
            }
        }
    }

    fn workdir(&self) -> Result<PathBuf, Refusal> {
        if self.job.worktree_removed_at.is_some() {
            return Err(refusal(
                "worktree_removed",
                format!("{}'s worktree was removed", self.job.name),
            ));
        }
        self.job.workdir.as_ref().map(PathBuf::from).ok_or_else(|| {
            refusal(
                "no_workspace",
                format!("{} has no workspace", self.job.name),
            )
        })
    }

    /// Look at the files and git for calls that need it. Small local reads,
    /// done inline: the agent waits for the answer anyway.
    async fn observe(&self, pack: Option<&Pack>, cmd: &XapCmd) -> Result<Observed, Refusal> {
        use xherd_flow::xap::{HANDOFF, SPEC_DIR, doc_path, gate_docs};
        // Every gate and commit proposal of a pack that asks for it leaves a valid memory.md.
        if matches!(cmd, XapCmd::GateOpen { .. } | XapCmd::CommitPropose { .. })
            && needs_memory_note(pack)
            && xherd_flow::xap::flow_of(&self.job, pack).is_ok()
        {
            let file = self.workdir()?.join(SPEC_DIR).join("memory.md");
            xherd_flow::memory::check(std::fs::read_to_string(file).ok().as_deref())?;
        }
        // AGENTS.md and CLAUDE.md at the root are shared memory: they change
        // through `xherd memory propose`, not in a task's commit, except while
        // merging the base branch (conflicts in them need resolving).
        if let XapCmd::CommitPropose { files, .. } = cmd
            && files
                .iter()
                .any(|f| matches!(f.trim_start_matches("./"), "AGENTS.md" | "CLAUDE.md"))
            && !self.env.git.merge_in_progress(&self.workdir()?).await
        {
            return Err(refusal(
                "memory_file",
                "AGENTS.md and CLAUDE.md are shared memory: do not commit them; propose changes with `xherd memory propose`",
            ));
        }
        // Files copied into the worktree stay out of commits (#340, R5).
        if let XapCmd::CommitPropose { files, .. } = cmd
            && !self.env.git.merge_in_progress(&self.workdir()?).await
        {
            let wd = self.workdir()?;
            let copied = xherd_git::copied_files(&wd)
                .map_err(|e| refusal("io", format!("the list of copied files: {e}")))?;
            // By path components, so a folder holding a copy is refused too.
            // `..` and absolute paths are resolved first.
            if let Some(f) = files.iter().find(|f| {
                let mut p = PathBuf::new();
                for c in wd.join(f).components() {
                    match c {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            p.pop();
                        }
                        c => p.push(c),
                    }
                }
                p.strip_prefix(&wd)
                    .is_ok_and(|p| copied.iter().any(|c| Path::new(c).starts_with(p)))
            }) {
                return Err(refusal(
                    "copied_file",
                    format!(
                        "{f} is or holds a file the repo profile copied into the worktree: do not commit it"
                    ),
                ));
            }
        }
        Ok(match cmd {
            XapCmd::GateOpen { .. } => {
                let wd = self.workdir()?;
                let mut facts = Vec::new();
                for d in gate_docs(&self.job, pack, cmd, &wd)? {
                    facts.push(self.doc_fact(&wd, d).await);
                }
                Observed::Docs(facts)
            }
            XapCmd::TasksSync { file } => {
                let wd = self.workdir()?;
                let tasks_file = self.tasks_file();
                let d = doc_path(file.as_deref().unwrap_or(&tasks_file), &wd)?;
                let text = inside(&wd, &d).and_then(|p| std::fs::read_to_string(p).ok());
                // A `verify:` that is not a shell command is refused now, before
                // the tasks are approved (editing it later re-opens the gate).
                if let Some(Ok(tasks)) = text.as_deref().map(xherd_flow::tasks::parse) {
                    for t in tasks {
                        if let Some(v) = &t.verify {
                            self.verify_syntax(&t.id, v).await?;
                            if let Some(fixed) = xherd_flow::tasks::fix_cargo_filters(v) {
                                return Err(refusal(
                                    "verify_invalid",
                                    format!(
                                        "{}: `cargo test` takes one filter before `--`; write: {fixed}",
                                        t.id
                                    ),
                                ));
                            }
                        }
                    }
                }
                Observed::Text(text)
            }
            XapCmd::TaskDone { id, .. } => {
                // Unknown task or none to run: `apply` decides.
                let verify = self
                    .job
                    .tasks
                    .iter()
                    .find(|t| &t.id == id && t.status != TaskStatus::Done)
                    .and_then(|t| t.verify.clone());
                match verify {
                    Some(command) => {
                        self.verify_syntax(id, &command).await?;
                        // Approved before `tasks sync` refused two cargo
                        // filters: run the corrected command (the report names it).
                        let command =
                            xherd_flow::tasks::fix_cargo_filters(&command).unwrap_or(command);
                        Observed::Verify(Some(self.run_verify(command).await?))
                    }
                    None => Observed::Verify(None),
                }
            }
            XapCmd::MemoryPropose { file, .. } => {
                let wd = self.workdir()?;
                if !wd.join("AGENTS.md").exists()
                    && let Some(repo) = &self.job.repo
                    && self
                        .env
                        .store
                        .memory_declined(repo, "AGENTS.md")
                        .await
                        .unwrap_or(false)
                {
                    return Err(refusal(
                        "memory_declined",
                        "the user declined a starter AGENTS.md for this repository; do not propose one",
                    ));
                }
                let f = file.as_deref().unwrap_or(xherd_flow::xap::MEMORY_PROPOSAL);
                let d = doc_path(f, &wd)?;
                Observed::Text(inside(&wd, &d).and_then(|p| std::fs::read_to_string(p).ok()))
            }
            XapCmd::AgentMemoryPropose { file, .. } => {
                let wd = self.workdir()?;
                let f = file
                    .as_deref()
                    .unwrap_or(xherd_flow::xap::AGENT_MEMORY_PROPOSAL);
                let d = doc_path(f, &wd)?;
                Observed::Text(inside(&wd, &d).and_then(|p| std::fs::read_to_string(p).ok()))
            }
            XapCmd::AgentPropose {
                instructions_file: Some(f),
                ..
            } => {
                let wd = self.workdir()?;
                let d = doc_path(f, &wd)?;
                Observed::Text(inside(&wd, &d).and_then(|p| std::fs::read_to_string(p).ok()))
            }
            XapCmd::HandoffWritten { file } => {
                let wd = self.workdir()?;
                let d = doc_path(file.as_deref().unwrap_or(HANDOFF), &wd)?;
                Observed::Exists(inside(&wd, &d).is_some())
            }
            XapCmd::CommitDone { sha, .. } => {
                let wd = self.workdir()?;
                let git = &self.env.git;
                let full = git.rev_parse(&wd, sha).await.ok();
                let (on_branch, files) = match &full {
                    Some(f) => (
                        git.is_ancestor(&wd, f, "HEAD").await,
                        git.commit_files(&wd, f).await.unwrap_or_default(),
                    ),
                    None => (false, Vec::new()),
                };
                Observed::Commit(CommitFact {
                    sha: full,
                    on_branch,
                    files,
                })
            }
            _ => Observed::Nothing,
        })
    }

    /// `verify:` must be one shell command: `sh -n` parses it without running
    /// it. Prose with a stray backtick or quote does not parse.
    async fn verify_syntax(&self, task: &str, command: &str) -> Result<(), Refusal> {
        let out = xherd_core::exec::run(
            xherd_core::exec::Cmd::new(["sh", "-n", "-c", command])
                .timeout(std::time::Duration::from_secs(5)),
        )
        .await;
        match out {
            Ok(o) if o.success() => Ok(()),
            Ok(o) => Err(refusal(
                "verify_invalid",
                format!(
                    "{task}: `verify:` is not one shell command ({}); write a single runnable \
                     command, or none and keep the notes in `contract`",
                    o.stderr.lines().next().unwrap_or("syntax error").trim()
                ),
            )),
            // No shell to check with: the run decides.
            Err(_) => Ok(()),
        }
    }

    /// Run a task's `verify:` command in the worktree (R-118). A deliberate
    /// inline exception to "slow work returns as `WorkDone`", like
    /// `commit_for_user`: the agent waits for the answer and the actor holds
    /// no other work meanwhile. `sh -c` with the agent user's allowlisted env.
    async fn run_verify(&self, command: String) -> Result<VerifyFact, Refusal> {
        let wd = self.workdir()?;
        // With the job's resolved toolchain, run through the same PATH the
        // agent's shells get (#180). `./`: dash's `.` searches PATH for bare names.
        let script = if wd.join(xherd_plugin::toolchain::ENV_FILE).is_file() {
            format!(". ./{}\n{command}", xherd_plugin::toolchain::ENV_FILE)
        } else {
            command.clone()
        };
        let out = xherd_core::exec::run(
            xherd_core::exec::Cmd::new(["sh", "-c", script.as_str()])
                .cwd(wd)
                .timeout(self.env.settings.get().verify_timeout)
                // As the user the agent is (R-1203): it can run the same.
                .as_agent(),
        )
        .await
        .map_err(|e| refusal("verify_failed", format!("verify `{command}`: {e}")))?;
        let mut text = out.stdout_str();
        text.push_str(&out.stderr);
        let lines: Vec<&str> = text.lines().collect();
        Ok(VerifyFact {
            command,
            code: out.code,
            timed_out: out.timed_out,
            tail: lines[lines.len().saturating_sub(20)..].join("\n"),
        })
    }

    /// Hash of a gate document as approvals see it (task progress in the
    /// tasks document does not count, R-107).
    fn doc_sha256(&self, wd: &Path, path: &str, bytes: &[u8]) -> String {
        let flow = self
            .job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .and_then(|p| p.flow(self.job.flow.as_deref().unwrap_or_default()));
        xherd_flow::approve::doc_sha256(flow, wd, path, bytes)
    }

    async fn doc_fact(&self, wd: &Path, path: String) -> DocFact {
        let rel = xherd_flow::xap::worktree_rel(&path);
        let state = match (wd.join(&rel).canonicalize(), wd.canonicalize()) {
            (Ok(abs), Ok(root)) if !abs.starts_with(&root) => DocState::Outside,
            (Ok(abs), Ok(_)) if abs.is_file() => match std::fs::read(&abs) {
                Ok(bytes) => {
                    let sha256 = self.doc_sha256(wd, &path, &bytes);
                    let text = String::from_utf8_lossy(&bytes);
                    let md = path.ends_with(".md");
                    let frontmatter_error = md
                        .then(|| xherd_flow::frontmatter::parse(&text).err())
                        .flatten();
                    let questions = if md {
                        xherd_flow::questions::parse(&text)
                    } else {
                        Vec::new()
                    };
                    let approved = self
                        .env
                        .store
                        .approved(&self.job.id, &path, &sha256)
                        .await
                        .unwrap_or(false);
                    DocState::Present {
                        sha256,
                        frontmatter_error,
                        approved,
                        questions,
                    }
                }
                Err(_) => DocState::Missing,
            },
            _ => DocState::Missing,
        };
        DocFact { path, state }
    }

    /// `.xherd/ledger/issues.jsonl` (R-131).
    fn append_issue(&self, call: &XapCall) -> std::io::Result<()> {
        use std::io::Write;
        let XapCmd::IssueAdd {
            title,
            severity,
            about,
            body,
        } = &call.cmd
        else {
            return Ok(());
        };
        let dir = self
            .workdir()
            .map_err(|e| std::io::Error::other(e.message))?
            .join(".xherd/ledger");
        std::fs::create_dir_all(&dir)?;
        let mut line = serde_json::to_vec(&json!({
            "id": call.id, "title": title, "severity": severity,
            "about": about, "body": body, "at": call.at,
        }))?;
        line.push(b'\n');
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("issues.jsonl"))?
            .write_all(&line)
    }

    // ---- user actions --------------------------------------------------------

    async fn on_user(&mut self, action: UserAction) -> Result<(), ActionError> {
        let before = self.job.status;
        let now = self.now();
        let mut payload = None;
        let kind = match &action {
            UserAction::Get => return Ok(()),
            UserAction::Permission { pid, answer, from } => {
                payload = Some(self.answer_permission(pid, *answer, *from).await?);
                "user.permission"
            }
            UserAction::Question { qid, answers, from } => {
                payload = Some(self.answer_question(qid, answers, *from).await?);
                "user.question"
            }
            UserAction::Start { port_base } => {
                self.start(*port_base).await?;
                return Ok(());
            }
            UserAction::Pause => {
                if next_status(self.job.status, Trigger::Pause).is_none() {
                    return Err(refuse(
                        "not_allowed",
                        format!("{} is {}", self.job.name, self.job.status),
                    ));
                }
                if self.begin_pause().await {
                    "user.pause-requested"
                } else {
                    "user.pause"
                }
            }
            UserAction::PauseNow => {
                if next_status(self.job.status, Trigger::Pause).is_none() {
                    return Err(refuse(
                        "not_allowed",
                        format!("{} is {}", self.job.name, self.job.status),
                    ));
                }
                if self.job.status.is_live() {
                    self.end_session().await;
                }
                self.job.pause_requested_at = None;
                self.job.fire(Trigger::Pause, now);
                "user.pause-all"
            }
            UserAction::Resume => {
                if self.job.worktree_removed_at.is_some() {
                    return Err(refuse(
                        "worktree_removed",
                        format!("{}'s worktree was removed", self.job.name),
                    ));
                }
                self.refuse_during_teardown()?;
                if self.job.fire(Trigger::Resume, now).is_none() {
                    return Err(refuse(
                        "not_allowed",
                        format!("{} is {}", self.job.name, self.job.status),
                    ));
                }
                // What teardown dropped is created again (#362).
                if self.job.teardown.take().is_some()
                    && let Some(s) = self.job.setup.as_mut()
                {
                    *s = Setup::default();
                }
                self.prepare_resume(true).await;
                self.after_limit_wait();
                "user.resume"
            }
            UserAction::CancelLimitWait => {
                if self.job.limit_wait.take().is_none() {
                    return Err(refuse(
                        "not_allowed",
                        format!("{} is not waiting for a limit", self.job.name),
                    ));
                }
                "user.limit-wait-cancelled"
            }
            UserAction::Cancel { remove_worktree } => {
                if next_status(self.job.status, Trigger::Cancel).is_some() {
                    if self.job.status.is_live() {
                        self.end_session().await;
                    }
                    self.job.pause_requested_at = None;
                    self.job.fire(Trigger::Cancel, now);
                } else {
                    return Err(refuse(
                        "not_allowed",
                        format!("{} is {}", self.job.name, self.job.status),
                    ));
                }
                if *remove_worktree {
                    // The cancel stands whatever the removal does.
                    self.log(None, "user.cancel", None).await;
                    self.commit(before).await;
                    let before = self.job.status;
                    if let Err(e) = self.request_removal(false).await {
                        self.log(
                            None,
                            "worktree-remove-failed",
                            Some(json!({"error": e.message})),
                        )
                        .await;
                        self.notify(
                            "error",
                            format!(
                                "{} was cancelled, but its worktree could not be removed: {}",
                                self.job.name, e.message
                            ),
                        );
                    }
                    self.commit(before).await;
                    return Ok(());
                }
                "user.cancel"
            }
            UserAction::RemoveWorktree { skip_teardown } => {
                if !matches!(self.job.status, Status::Done | Status::Cancelled) {
                    return Err(refuse(
                        "not_allowed",
                        format!(
                            "{} is {}: only a done or cancelled job's worktree can be removed",
                            self.job.name, self.job.status
                        ),
                    ));
                }
                if self.job.worktree_removed_at.is_some() {
                    return Ok(());
                }
                // A refused removal may still have changed the teardown.
                if let Err(e) = self.request_removal(*skip_teardown).await {
                    self.commit(before).await;
                    return Err(e);
                }
                "user.remove-worktree"
            }
            UserAction::Send { text } => {
                if self.job.status == Status::Parked {
                    self.unpark_with(text.clone()).await;
                } else {
                    let enters = self.enters_for(text);
                    self.send(text, enters).await?;
                }
                self.keep_note(text).await;
                // A message while a question is open is its answer (xap.md `ask`).
                if matches!(self.job.gate, Some(Gate::Question { .. })) {
                    self.job.gate = None;
                    self.job.generation += 1;
                    // No-op for a parked agent (already queued).
                    self.job.fire(Trigger::UserInput, self.now());
                    "user.answer"
                } else {
                    "user.send"
                }
            }
            UserAction::Ask { text } => {
                self.ask(text).await?;
                self.keep_note(text).await;
                payload = Some(json!({"chars": text.trim().chars().count()}));
                "user.ask"
            }
            UserAction::Finish => {
                let Some(hold) = self.job.ask_hold.take() else {
                    return Err(refuse(
                        "not_asked",
                        format!("{} has no Ask session to finish", self.job.name),
                    ));
                };
                if self.job.status.is_live() {
                    self.end_session().await;
                }
                self.job.pause_requested_at = None;
                // Still queued, the Ask text was never delivered: drop it so
                // a later Resume types the pack's `resume` command and a new
                // Ask is not refused `prompt_pending`.
                self.job.next_prompt = None;
                let trigger = if hold.was_watching && self.job.pr_url.is_some() {
                    Trigger::Finish
                } else {
                    Trigger::Pause
                };
                self.job.fire(trigger, now);
                "user.finish"
            }
            UserAction::Approve {
                reason,
                expect,
                message,
            } => {
                self.approve(reason.clone(), expect, message.clone(), false)
                    .await?;
                // The user moved the flow on: an Ask session ends (R8).
                self.job.ask_hold = None;
                "user.approve"
            }
            UserAction::RequestChanges { comment } => {
                self.request_changes(comment).await?;
                self.keep_note(comment).await;
                self.job.ask_hold = None;
                "user.request-changes"
            }
            UserAction::SetAutonomy { level } => {
                self.set_autonomy(*level).await?;
                "user.autonomy"
            }
            UserAction::MemoryAccept { text } => {
                self.memory_accept(text.clone()).await?;
                self.check_branch_commits();
                "user.memory-accept"
            }
            UserAction::MemoryDismiss => {
                if self.job.memory_proposal.take().is_none() {
                    return Ok(());
                }
                // A starter AGENTS.md declined: no more proposals for the repo.
                if let (Ok(wd), Some(repo)) = (self.workdir(), self.job.repo.clone())
                    && !wd.join("AGENTS.md").exists()
                {
                    let _ = self.env.store.put_memory_declined(&repo, "AGENTS.md").await;
                }
                "user.memory-dismiss"
            }
            UserAction::CommitChanges {
                files,
                subject,
                accept,
            } => {
                self.commit_changes(files, subject, *accept).await?;
                self.check_branch_commits();
                "user.commit-changes"
            }
            UserAction::AgentMemoryClear => {
                if self.job.agent_memory_proposal.take().is_none() {
                    return Ok(());
                }
                "user.agent-memory-clear"
            }
            UserAction::MarkDone => {
                if self.job.flow.is_some() {
                    return Err(refuse(
                        "not_allowed",
                        format!(
                            "{} has a workflow: it is done when its PR is merged",
                            self.job.name
                        ),
                    ));
                }
                if next_status(self.job.status, Trigger::MarkDone).is_none() {
                    return Err(refuse(
                        "not_allowed",
                        format!(
                            "{} is {}: only an idle, waiting, paused or parked job can be marked done",
                            self.job.name, self.job.status
                        ),
                    ));
                }
                if self.job.status.is_live() {
                    self.end_session().await;
                }
                self.job.pause_requested_at = None;
                self.job.fire(Trigger::MarkDone, now);
                "user.mark-done"
            }
            UserAction::AttachAgent { snapshot } => {
                if !self.job.agents.is_empty() {
                    return Err(refuse(
                        "has_agent",
                        format!("{} already belongs to an agent", self.job.name),
                    ));
                }
                payload = Some(json!({"agent": snapshot.id, "version": snapshot.version}));
                // The job runs on its connection, which the agent's choice
                // stands in for from now on (`provider_choice`).
                let mut snapshot = (**snapshot).clone();
                snapshot.provider = self.job.provider.clone();
                self.job.set_agent(snapshot);
                self.job.pinned = true;
                // The supervisor counts a running job against its agent's
                // `maxLiveJobs` from now on, not only from its next spawn.
                let _ = self.env.sup.send(SupEvent::AgentChanged {
                    id: self.job.id.clone(),
                    agent: self.job.current_agent.clone(),
                });
                self.job.suggestion = None;
                self.job.agent_draft = None;
                "user.attach-agent"
            }
            UserAction::SuggestionDismiss => {
                match self.job.suggestion.as_mut() {
                    Some(s) if !s.dismissed => s.dismissed = true,
                    _ => return Ok(()),
                }
                "user.suggestion-dismiss"
            }
            UserAction::CheckPr => {
                self.check_pr()?;
                "user.pr-check"
            }
            UserAction::ResolveConflicts => {
                self.resolve_conflicts().await?;
                "user.resolve-conflicts"
            }
            UserAction::FixChecks => {
                self.fix_checks().await?;
                "user.fix-checks"
            }
            UserAction::ShipAgain => {
                self.ship_again().await?;
                "user.ship-again"
            }
            UserAction::Promote {
                flow,
                stage_agents,
                fresh_checks,
                agents,
            } => {
                self.promote(flow, stage_agents, fresh_checks, agents)
                    .await?;
                "user.promote"
            }
            UserAction::SwitchFlow {
                pack,
                flow,
                stage_agents,
                fresh_checks,
                agents,
            } => {
                self.user_pick(pack, flow, stage_agents, fresh_checks, agents)
                    .await?;
                "user.pick-flow"
            }
            UserAction::FinishLocal => {
                self.require_stopped_without_origin()?;
                if self.job.status.is_live() {
                    self.end_session().await;
                }
                self.job.pause_requested_at = None;
                self.job.fire(Trigger::MarkDone, now);
                "user.finish-local"
            }
            UserAction::Pushed { head } => {
                // The push already happened: record it whatever the status.
                payload = Some(json!({"sha": head}));
                self.check_branch_commits();
                "user.push"
            }
            UserAction::ActionRun {
                id,
                approve,
                port_base,
            } => {
                self.refuse_during_teardown()?;
                self.run_action(id, *approve, *port_base).await?;
                return Ok(());
            }
            UserAction::ActionStop { id } => {
                self.require_running_action(id)?;
                self.begin_stop(id, None).await;
                return Ok(());
            }
            UserAction::ActionRestart { id, approve } => {
                self.refuse_during_teardown()?;
                self.require_running_action(id)?;
                if self.stopping.contains(id) {
                    return Err(refuse("action_stopping", format!("`{id}` is stopping")));
                }
                self.begin_stop(id, Some(*approve)).await;
                return Ok(());
            }
            UserAction::ActionRemove { id } => {
                let gone = xherd_core::action::remove(&mut self.job, id)?;
                if matches!(&gone.last, Some(r) if r.state == xherd_core::action::ActionState::Running)
                {
                    let session = xherd_core::action::session_name(&self.job.name, id);
                    if let Err(e) = self.env.driver.stop_session(&session).await {
                        tracing::warn!(job = %self.job.name, %session, "{}", e);
                    }
                }
                self.stopping.remove(id);
                let _ = std::fs::remove_file(self.env.paths.action_log(&self.job.id, id));
                self.log(None, "action-removed", Some(json!({"id": id})))
                    .await;
                self.commit(before).await;
                return Ok(());
            }
            UserAction::ActionApprove { id, hash, profile } => {
                if !self.job.actions.iter().any(|a| a.def.id == *id) {
                    return Err(refuse("action_unknown", format!("no action `{id}`")));
                }
                if !xherd_core::action::approve(&mut self.job, id, hash) {
                    return Err(refuse(
                        "action_changed",
                        format!("the command of `{id}` changed since it was shown"),
                    ));
                }
                self.log(
                    None,
                    "action-saved",
                    Some(json!({"id": id, "profile": profile})),
                )
                .await;
                self.commit(before).await;
                return Ok(());
            }
            UserAction::ActionsCardDismiss => {
                if self.job.actions_card_dismissed {
                    return Ok(());
                }
                self.job.actions_card_dismissed = true;
                "user.actions-card-dismiss"
            }
            UserAction::SetMode { mode, launch } => {
                if self.job.permission_mode == Some(*mode) {
                    return Ok(());
                }
                if let Some(p) = self.profile().await
                    && let Some(cap) = p.permission_mode
                    && *mode > cap
                {
                    return Err(above_profile(
                        "tool permission mode",
                        &mode.to_string(),
                        &cap.to_string(),
                        &p.name,
                    ));
                }
                self.job.lowered.retain(|l| l.field != "permissionMode");
                self.job.permission_mode = Some(*mode);
                self.job.pinned = true;
                self.job.launch = Some(launch.clone());
                "user.mode"
            }
            UserAction::SetModel { model, launch } => {
                // The same name may come from a tier: asking for it still counts.
                if self.job.model == *model && self.job.requested_model == *model {
                    return Ok(());
                }
                self.job.requested_model = model.clone();
                self.job.model = model.clone();
                self.job.pinned = true;
                self.job.launch = Some(launch.clone());
                "user.model"
            }
        };
        self.log(None, kind, payload).await;
        self.commit(before).await;
        Ok(())
    }

    /// A permission request from the runtime's hook (R19): a card waits, the
    /// job is blocked until the last one is answered.
    async fn on_permission(
        &mut self,
        req: PermRequest,
        reply: oneshot::Sender<Option<PermOption>>,
    ) {
        use xherd_core::chat::{ChatBody, Resolution};
        use xherd_core::job::{WaitKind, Waiting};
        let runtime = self
            .job
            .runtime
            .as_deref()
            .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME);
        let has_chat = self.job.driver == xherd_core::job::Driver::Acp
            || self
                .env
                .runtimes
                .get(runtime)
                .and_then(|k| k.terminal.as_ref())
                .is_some_and(|t| t.chat.is_some());
        let waiting = self.permission_replies.len();
        if req.tool == xherd_core::chat::QUESTION_TOOL || !self.job.status.is_live() || !has_chat {
            let _ = reply.send(None);
            return;
        }
        if waiting >= PERMISSIONS_MAX {
            let _ = reply.send(None);
            let summary = xherd_core::chat::summary(&req.tool, &req.input);
            let how = Some("not-shown");
            self.log_card("permission.ended", None, &req.tool, &summary, how)
                .await;
            return;
        }
        let before = self.job.status;
        let id = format!("p_{}", xherd_core::new_id());
        let mut options = vec![PermOption::Allow];
        if req.suggestions {
            options.push(PermOption::AllowAlways);
        }
        options.push(PermOption::Deny);
        let summary = xherd_core::chat::summary(&req.tool, &req.input);
        self.job.waiting.push(Waiting {
            id: id.clone(),
            kind: WaitKind::Permission,
            since: self.now(),
            tool: Some(req.tool.clone()),
            summary: summary.clone(),
            options: options.clone(),
            questions: Vec::new(),
            answerable: true,
        });
        self.permission_replies.insert(
            id.clone(),
            PendingPermission {
                reply,
                tool: req.tool.clone(),
                input: req.input,
                agent_id: req.agent_id,
            },
        );
        self.notify_waiting(&format!("wants to use {}", req.tool), &summary);
        let card = Some(("pid", id.as_str()));
        self.log_card("permission.asked", card, &req.tool, &summary, None)
            .await;
        let wait = self.env.settings.get().permission_wait;
        if !wait.is_zero() {
            let (tx, generation) = (self.tx.clone(), self.job.generation);
            let pid = id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                let _ = tx.send(Msg::WorkDone {
                    generation,
                    result: WorkResult::PermissionTimeout { pid },
                });
            });
        }
        self.job.fire(Trigger::Blocked, self.now());
        if self.job.status == Status::Blocked {
            self.job.screen_blocked = false;
            let n = self.permission_replies.len();
            self.job.block_reason = Some(if n == 1 {
                "permission".into()
            } else {
                format!("{n} permissions")
            });
        }
        if let Some(session) = self.chat.as_ref().map(|f| f.session.clone()) {
            self.chat_emit(
                &session,
                vec![(
                    ChatBody::Permission {
                        id,
                        tool: req.tool.clone(),
                        summary,
                        options,
                        state: Resolution::Waiting,
                    },
                    None,
                )],
            );
        }
        self.commit(before).await;
    }

    /// A waiting request's tool and whole input (R10). The input stays in
    /// memory: never stored, logged or put in events.
    fn permission_input(&self, pid: &str) -> Result<Value, ActionError> {
        let Some(p) = self.permission_replies.get(pid) else {
            return Err(refuse("already_answered", "that permission is not waiting"));
        };
        Ok(json!({"id": pid, "tool": p.tool, "input": p.input}))
    }

    /// A waiting permission ends with no answer from the user (R19): the hook
    /// gets `None` (the runtime asks in its own prompt), the card leaves
    /// `waiting` and its chat event is resolved. With none left, the job stays
    /// blocked until the next hook shows the runtime moved on.
    async fn end_permission(&mut self, pid: &str, state: xherd_core::chat::Resolution) {
        use xherd_core::job::WaitKind;
        let before = self.job.status;
        if !self.close_permission(pid, state).await {
            return;
        }
        let by_permission = self
            .job
            .block_reason
            .as_deref()
            .is_some_and(|r| r.ends_with("permission") || r.ends_with("permissions"));
        if self.job.status == Status::Blocked && by_permission {
            let n = self
                .job
                .waiting
                .iter()
                .filter(|w| w.kind == WaitKind::Permission)
                .count();
            self.job.block_reason = Some(match n {
                0 => "permission: answer in the terminal".into(),
                1 => "permission".into(),
                n => format!("{n} permissions"),
            });
        }
        self.commit(before).await;
    }

    /// Takes the card off `waiting`, gives its hook no decision and resolves
    /// its chat event, without saving the job. False when it was not waiting.
    async fn close_permission(&mut self, pid: &str, state: xherd_core::chat::Resolution) -> bool {
        use xherd_core::chat::{ChatBody, Resolution};
        use xherd_core::job::WaitKind;
        let Some(i) = self
            .job
            .waiting
            .iter()
            .position(|w| w.id == pid && w.kind == WaitKind::Permission)
        else {
            return false;
        };
        let w = self.job.waiting.remove(i);
        if let Some(p) = self.permission_replies.remove(pid) {
            let _ = p.reply.send(None);
        }
        let how = match state {
            Resolution::InTerminal => Some("in-terminal"),
            Resolution::TimedOut => Some("time-limit"),
            Resolution::Lost => Some("restart"),
            Resolution::SessionEnded => Some("session-end"),
            Resolution::Waiting | Resolution::Answered { .. } => None,
        };
        let tool = w.tool.as_deref().unwrap_or_default();
        let card = Some(("pid", w.id.as_str()));
        self.log_card("permission.ended", card, tool, &w.summary, how)
            .await;
        if let Some(session) = self.chat.as_ref().map(|f| f.session.clone()) {
            self.chat_emit(
                &session,
                vec![(
                    ChatBody::Permission {
                        id: w.id,
                        tool: w.tool.unwrap_or_default(),
                        summary: w.summary,
                        options: w.options,
                        state,
                    },
                    None,
                )],
            );
        }
        true
    }

    /// The session is over or replaced: its permission requests end with no
    /// decision and its cards, questions too, leave `waiting`. The caller saves.
    async fn end_cards(&mut self) {
        use xherd_core::job::WaitKind;
        let ids: Vec<String> = self
            .job
            .waiting
            .iter()
            .filter(|w| w.kind == WaitKind::Permission)
            .map(|w| w.id.clone())
            .collect();
        for id in ids {
            self.close_permission(&id, xherd_core::chat::Resolution::SessionEnded)
                .await;
        }
        let questions: Vec<(String, String)> = self
            .job
            .waiting
            .iter()
            .filter(|w| w.kind == WaitKind::Question)
            .map(|w| (w.id.clone(), w.summary.clone()))
            .collect();
        self.job.waiting.retain(|w| w.kind != WaitKind::Question);
        for (qid, summary) in questions {
            let id = Some(("qid", qid.as_str()));
            let tool = xherd_core::chat::QUESTION_TOOL;
            let how = Some("session-end");
            self.log_card("question.ended", id, tool, &summary, how)
                .await;
        }
    }

    /// At the actor's start: the requests still in `waiting` lost their hook
    /// with the daemon, so the runtime shows its own prompt (R19).
    async fn lose_permissions(&mut self) {
        use xherd_core::job::WaitKind;
        let ids: Vec<String> = self
            .job
            .waiting
            .iter()
            .filter(|w| w.kind == WaitKind::Permission)
            .map(|w| w.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        // The follower only exists to append the resolutions to the chat log.
        let made = self.chat.is_none();
        if made && let Some(session) = self.job.session.clone() {
            self.chat = Some(self.new_chat_follow(&session));
        }
        for id in ids {
            self.end_permission(&id, xherd_core::chat::Resolution::Lost)
                .await;
        }
        if made && !self.job.status.is_live() {
            self.chat = None;
        }
    }

    /// Hooks whose request ended (the CLI or the connection broke) leave
    /// `waiting`: the runtime shows its own prompt (R19).
    async fn drop_gone_permissions(&mut self) {
        let gone: Vec<String> = self
            .permission_replies
            .iter()
            .filter(|(_, p)| p.reply.is_closed())
            .map(|(id, _)| id.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        // A killed session takes its hook with it, and the reconcile that
        // notices comes later: that is not an answer in the terminal (R9).
        let name = self.ctx().name;
        let lost = matches!(self.env.driver.sessions().await, Ok(s) if !s.contains(&name));
        let state = if lost {
            xherd_core::chat::Resolution::SessionEnded
        } else {
            xherd_core::chat::Resolution::InTerminal
        };
        for id in gone {
            self.end_permission(&id, state.clone()).await;
        }
    }

    /// Cards the runtime's reports show were answered in its terminal (R19):
    /// the tool ran (the same call, by the same agent), or the turn ended with
    /// no background task that could still be asking. An ACP job has no
    /// terminal: a card left at the end of its turn was dropped unanswered.
    async fn end_answered_in_terminal(&mut self, r: &Report) {
        let ids: Vec<String> = match r.event {
            ReportEvent::PostToolUse => {
                let tool = r.payload.get("tool_name").and_then(Value::as_str);
                let input = r.payload.get("tool_input").unwrap_or(&Value::Null);
                let agent = r.payload.get("agent_id").and_then(Value::as_str);
                // `waiting` is in arrival order: the oldest match ends.
                self.job
                    .waiting
                    .iter()
                    .find(|w| {
                        self.permission_replies.get(&w.id).is_some_and(|p| {
                            Some(p.tool.as_str()) == tool
                                && p.input == *input
                                && p.agent_id.as_deref() == agent
                        })
                    })
                    .map(|w| w.id.clone())
                    .into_iter()
                    .collect()
            }
            ReportEvent::Stop | ReportEvent::Idle
                if !xherd_core::report::background_may_ask(&r.payload) =>
            {
                self.permission_replies.keys().cloned().collect()
            }
            _ => return,
        };
        let state = if self.job.driver == xherd_core::job::Driver::Acp {
            xherd_core::chat::Resolution::SessionEnded
        } else {
            xherd_core::chat::Resolution::InTerminal
        };
        for id in ids {
            self.end_permission(&id, state.clone()).await;
        }
    }

    /// The user's answer to a permission card (R20): the hook gets it, the
    /// card leaves `waiting`, and the job runs again once none is left.
    async fn answer_permission(
        &mut self,
        pid: &str,
        answer: PermOption,
        from: AnsweredFrom,
    ) -> Result<Value, ActionError> {
        use xherd_core::chat::{ChatBody, Resolution};
        let Some(i) = self.job.waiting.iter().position(|w| w.id == pid) else {
            return Err(refuse("already_answered", "that permission is not waiting"));
        };
        if !self.job.waiting[i].options.contains(&answer) {
            return Err(refuse("not_offered", "that answer is not offered here"));
        }
        let w = self.job.waiting.remove(i);
        if let Some(p) = self.permission_replies.remove(pid) {
            let _ = p.reply.send(Some(answer));
        }
        let name = match answer {
            PermOption::Allow => "allow",
            PermOption::AllowAlways => "allow-always",
            PermOption::Deny => "deny",
        };
        if let Some(session) = self.chat.as_ref().map(|f| f.session.clone()) {
            self.chat_emit(
                &session,
                vec![(
                    ChatBody::Permission {
                        id: w.id.clone(),
                        tool: w.tool.clone().unwrap_or_default(),
                        summary: w.summary.clone(),
                        options: w.options.clone(),
                        state: Resolution::Answered {
                            answer: name.into(),
                            from,
                        },
                    },
                    None,
                )],
            );
        }
        let by_permission = self
            .job
            .block_reason
            .as_deref()
            .is_some_and(|r| r.ends_with("permission") || r.ends_with("permissions"));
        if !self.job.permission_waiting() && self.job.status == Status::Blocked && by_permission {
            self.job.fire(Trigger::Working, self.now());
        } else if by_permission && self.job.status == Status::Blocked {
            let n = self.permission_replies.len();
            self.job.block_reason = Some(if n == 1 {
                "permission".into()
            } else {
                format!("{n} permissions")
            });
        }
        Ok(
            json!({"pid": w.id, "tool": w.tool, "summary": card_summary(&w.summary), "answer": name, "from": from}),
        )
    }

    /// The user's answers to a question card (R22, R-518), one list of
    /// 0-based options per question, typed page by page, each only once the
    /// screen shows that page. It skips `send`'s `agent_blocked` refusal on
    /// purpose: the keys go into the dialog that blocks the agent. The card
    /// leaves `waiting` now; its chat event resolves when the question's tool
    /// result arrives.
    async fn answer_question(
        &mut self,
        qid: &str,
        answers: &[Vec<usize>],
        from: AnsweredFrom,
    ) -> Result<Value, ActionError> {
        use xherd_core::chat::{
            question_keys, question_on_screen, question_submit_on_screen, question_untouched,
        };
        use xherd_core::job::WaitKind;
        let Some(i) = self
            .job
            .waiting
            .iter()
            .position(|w| w.id == qid && w.kind == WaitKind::Question)
        else {
            return Err(refuse("already_answered", "that question is not waiting"));
        };
        let w = &self.job.waiting[i];
        if !w.answerable || w.questions.is_empty() {
            return Err(refuse(
                "question_not_answerable",
                "answer this question in the terminal",
            ));
        }
        let questions = w.questions.clone();
        let several = questions.len() > 1;
        let pages: Vec<Vec<String>> = questions
            .iter()
            .zip(answers)
            .map(|(q, picks)| question_keys(q, picks, several))
            .collect();
        if answers.len() != questions.len() || pages.iter().any(Vec::is_empty) {
            return Err(refuse("not_offered", "that answer is not offered here"));
        }
        let label = questions
            .iter()
            .zip(answers)
            .map(|(q, picks)| {
                let labels: Vec<&str> =
                    picks.iter().map(|p| q.options[*p].label.as_str()).collect();
                let labels = labels.join(", ");
                match (several, q.header.as_str()) {
                    (false, _) => labels,
                    (true, "") => format!("{}: {labels}", q.question),
                    (true, header) => format!("{header}: {labels}"),
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        if !self.job.status.is_live() {
            return Err(refuse(
                "not_live",
                format!("{} is {}", self.job.name, self.job.status),
            ));
        }
        // A lone single-select takes its number wherever the cursor is; the
        // other keys count from a page as it opened.
        let plain = !several && !questions[0].multi_select;
        let not_shown = "the terminal does not show that question: answer there";
        let partly = "partly answered: finish in the terminal";
        for (n, (q, keys)) in questions.iter().zip(&pages).enumerate() {
            self.press_when(
                |s| question_on_screen(s, q) && (plain || question_untouched(s)),
                keys,
                n > 0,
                if n == 0 { not_shown } else { partly },
            )
            .await?;
        }
        if several {
            self.press_when(question_submit_on_screen, &["1".into()], true, partly)
                .await?;
        }
        let w = self.job.waiting.remove(i);
        self.question_from
            .insert(qid.to_string(), (label.clone(), from));
        Ok(
            json!({"qid": qid, "tool": w.tool, "summary": card_summary(&w.summary), "answer": label, "from": from}),
        )
    }

    /// Types `keys` once the screen passes `shown`, else refuses with
    /// `refusal`. With `redraw` the screen gets 2 s to show the next page.
    /// Keys go one at a time: the dialog drops those that arrive together.
    async fn press_when(
        &self,
        shown: impl Fn(&str) -> bool,
        keys: &[String],
        redraw: bool,
        refusal: &str,
    ) -> Result<(), ActionError> {
        const STEP: std::time::Duration = std::time::Duration::from_millis(100);
        let mut tries = if redraw { 20 } else { 0 };
        loop {
            let screen = self
                .env
                .driver
                .capture(&self.ctx(), 60)
                .await
                .map_err(|e| refuse("driver", e.0))?;
            if shown(&screen) {
                break;
            }
            if tries == 0 {
                return Err(refuse("question_not_shown", refusal));
            }
            tries -= 1;
            tokio::time::sleep(STEP).await;
        }
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(STEP).await;
            }
            self.env
                .driver
                .send_keys(&self.ctx(), std::slice::from_ref(key))
                .await
                .map_err(|e| refuse("driver", e.0))?;
        }
        Ok(())
    }

    /// Ask (#121, R5–R7): resume an agent that has no session with the
    /// user's text (through the pack's `ask` command) as its first prompt, continuing the last conversation, and
    /// hold the session open (no auto-approval, no move to watching) until the
    /// agent does flow work, the user decides a gate, or finishes it.
    async fn ask(&mut self, text: &str) -> Result<(), ActionError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(refuse("usage", "say what to ask"));
        }
        if self.job.worktree_removed_at.is_some() {
            return Err(refuse(
                "worktree_removed",
                format!("{}'s worktree was removed", self.job.name),
            ));
        }
        let status = self.job.status;
        if !matches!(
            status,
            Status::Paused | Status::Parked | Status::Watching | Status::Error
        ) {
            return Err(refuse(
                "not_allowed",
                format!(
                    "{} is {status}: Ask needs a job with no session",
                    self.job.name
                ),
            ));
        }
        // A command waits (after an approval, say): Resume delivers it; Ask
        // would replace it.
        if self.job.next_prompt.is_some() {
            return Err(refuse(
                "prompt_pending",
                format!("{} has a command waiting: resume it first", self.job.name),
            ));
        }
        // R1–R3 (missing commits): through the pack's `ask` command, which
        // turns a requested change into tasks and commit proposals; the bare
        // text when the job has no pack or its pack has no such command.
        let prompt = self
            .pack_command_with("ask", &[("prompt", text)])
            .unwrap_or_else(|| text.to_string());
        let now = self.now();
        self.job.next_prompt = Some(prompt);
        self.job.fire(Trigger::Resume, now);
        self.prepare_resume(false).await;
        self.job.ask_hold = Some(xherd_core::job::AskHold {
            at: now,
            was_watching: status == Status::Watching,
        });
        Ok(())
    }

    /// Resolve conflicts (#139, R14): a clean session with the pack's
    /// `conflicts` command, which merges the PR's base into the branch. The
    /// base goes through `pr::base_ref`, since it is typed into the terminal.
    async fn resolve_conflicts(&mut self) -> Result<(), ActionError> {
        let name = self.job.name.clone();
        if self.job.pr_url.is_none() {
            return Err(refuse(
                "no_pr",
                format!("{name} has no pull request to update"),
            ));
        }
        if self.job.worktree_removed_at.is_some() {
            return Err(refuse(
                "worktree_removed",
                format!("{name}'s worktree was removed"),
            ));
        }
        let no_command = || {
            refuse(
                "not_allowed",
                format!("{name}'s flow has no command to resolve conflicts"),
            )
        };
        if !self
            .job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .is_some_and(|p| p.commands.contains_key("conflicts"))
        {
            return Err(no_command());
        }
        let status = self.job.status;
        if next_status(status, Trigger::ResolveConflicts).is_none() {
            return Err(refuse(
                "not_allowed",
                format!(
                    "{name} is {status}: resolving conflicts needs a job with no turn under way"
                ),
            ));
        }
        if self.job.gate.is_some() {
            return Err(refuse(
                "not_allowed",
                format!("{name} waits at a gate: decide the open gate first"),
            ));
        }
        if self.job.next_prompt.is_some() {
            return Err(refuse(
                "prompt_pending",
                format!("{name} has a command waiting: resume it first"),
            ));
        }
        let Some(base) =
            xherd_core::pr::base_ref(self.job.pr_base.as_deref(), self.job.base.as_deref())
        else {
            return Err(refuse(
                "not_allowed",
                format!("the base branch of {name}'s pull request is unknown"),
            ));
        };
        let Some(command) = self.pack_command_with("conflicts", &[("base", &base)]) else {
            return Err(no_command());
        };
        if status == Status::Idle {
            self.end_session().await;
        }
        self.job.pause_requested_at = None;
        self.job.next_prompt = Some(command);
        // A clean session: the merge needs no earlier conversation.
        self.resume_session = None;
        self.job.ask_hold = None;
        self.job.fire(Trigger::ResolveConflicts, self.now());
        Ok(())
    }

    /// Fix failing checks (R5): a clean session with the pack's `ci-fix`
    /// command, which reads `ci-failures.json`. The daemon checked the job
    /// first; the actor checks it again, and that the flow has the command.
    async fn fix_checks(&mut self) -> Result<(), ActionError> {
        if let Some((code, message)) = xherd_core::pr::fix_checks_refusal(&self.job) {
            return Err(refuse(code, message));
        }
        let name = self.job.name.clone();
        let no_command = || {
            refuse(
                "not_allowed",
                format!("{name}'s flow has no command to fix failing checks"),
            )
        };
        let Some(command) = self.pack_command_with("ciFix", &[]) else {
            return Err(no_command());
        };
        if self.job.status == Status::Idle {
            self.end_session().await;
        }
        self.job.pause_requested_at = None;
        self.job.next_prompt = Some(command);
        // A clean session: the fix needs no earlier conversation.
        self.resume_session = None;
        self.job.ask_hold = None;
        self.job.fire(Trigger::FixChecks, self.now());
        Ok(())
    }

    /// R9, R10: only a job that shipped without a remote and stopped can be
    /// shipped again or finished locally.
    fn require_stopped_without_origin(&self) -> Result<(), ActionError> {
        if stopped_without_origin(&self.job) {
            return Ok(());
        }
        Err(refuse(
            "not_stopped",
            format!(
                "{} is not stopped after a ship without a remote",
                self.job.name
            ),
        ))
    }

    /// Ship again (R9): a clean session with the ship stage's command.
    async fn ship_again(&mut self) -> Result<(), ActionError> {
        self.require_stopped_without_origin()?;
        let name = self.job.name.clone();
        if self.job.worktree_removed_at.is_some() {
            return Err(refuse(
                "worktree_removed",
                format!("{name}'s worktree was removed"),
            ));
        }
        let pack = self.job.pack.as_deref().and_then(|p| self.env.packs.get(p));
        let template = pack
            .zip(self.job.flow.as_deref())
            .and_then(|(p, f)| p.flow(f))
            .and_then(|f| {
                f.stages
                    .iter()
                    .find(|s| s.role == xherd_core::domain::Role::Ship)
            })
            .and_then(|s| s.command.clone());
        let Some(command) = template.and_then(|t| {
            pack?
                .command(self.runtime_name(), &t, &[])
                .map_err(|e| tracing::warn!(agent = %name, error = %e, "no ship command"))
                .ok()
        }) else {
            return Err(refuse(
                "not_allowed",
                format!("{name}'s flow has no ship command"),
            ));
        };
        if self.job.status == Status::Idle {
            self.end_session().await;
        }
        self.job.pause_requested_at = None;
        self.job.next_prompt = Some(command);
        self.resume_session = None;
        self.job.ask_hold = None;
        self.job.no_origin = false;
        self.job.fire(Trigger::ShipAgain, self.now());
        Ok(())
    }

    /// Promote the job to the `to` flow (#365, R6-R7): its worktree, branch,
    /// done commits and `memory.md` stay; it restarts at that flow's first
    /// stage in a new session. Checked again here: the job may have moved
    /// since `Daemon::promote` read it.
    async fn promote(
        &mut self,
        to: &str,
        stage_agents: &BTreeMap<String, xherd_core::agent_def::StageAgent>,
        fresh_checks: &BTreeSet<String>,
        agents: &BTreeMap<String, xherd_core::agent_def::JobAgent>,
    ) -> Result<(), ActionError> {
        let name = self.job.name.clone();
        let builtin = self.job.pack.as_deref() == Some(xherd_flow::BUILTIN);
        let from = self.job.flow.clone().unwrap_or_default();
        if !builtin || !xherd_core::new::promote_targets(&from).contains(&to) {
            return Err(refuse("not_allowed", not_promotable(&name, to)));
        }
        if self.job.pr_url.is_some() {
            return Err(refuse(
                "has_pr",
                format!("{name} has a pull request: it stays on the {from} flow"),
            ));
        }
        if next_status(self.job.status, Trigger::Promote).is_none() {
            return Err(refuse(
                "not_allowed",
                format!(
                    "{name} is {}: promote it when it waits for you, idles, is paused or failed",
                    self.job.status
                ),
            ));
        }
        if self.job.worktree_removed_at.is_some() {
            return Err(refuse(
                "worktree_removed",
                format!("{name}'s worktree was removed"),
            ));
        }
        if self.job.no_origin {
            return Err(refuse(
                "not_allowed",
                format!("{name} has no remote: finish it locally or give it one"),
            ));
        }
        let Some(pack) = self.env.packs.get(xherd_flow::BUILTIN) else {
            return Err(refuse("not_allowed", "the built-in pack is not installed"));
        };
        let flow = pack.flow(to);
        let Some((flow, stage)) = flow.and_then(|f| Some((f, f.stages.first()?.id.clone()))) else {
            return Err(refuse("not_allowed", format!("the pack has no {to} flow")));
        };
        let key = self.job.ticket_ref().to_string();
        let note = promote_note(&from);
        let command = pack
            .command(
                self.runtime_name(),
                &flow.start,
                &[("key", &key), ("prompt", &note), ("commit", "")],
            )
            .map_err(|e| refuse("flow", e))?
            .trim_end()
            .to_string();
        self.switch_flow(
            to,
            &stage,
            command,
            stage_agents,
            fresh_checks,
            agents,
            &format!("promoted to {to}"),
        )
        .await;
        Ok(())
    }

    /// The user's pick for an `auto` job (R6, R7, R10): it answers the agent's
    /// question or settles its `FlowPick` gate (the same flow or another one).
    /// Once triage picked and no gate waits, the choice is made: refused.
    /// Checked again here: the job may have moved since `Daemon::pick_flow`.
    async fn user_pick(
        &mut self,
        pack_name: &str,
        flow_name: &str,
        stage_agents: &BTreeMap<String, xherd_core::agent_def::StageAgent>,
        fresh_checks: &BTreeSet<String>,
        agents: &BTreeMap<String, xherd_core::agent_def::JobAgent>,
    ) -> Result<(), ActionError> {
        use xherd_core::new::{FLOW_AUTO, FLOW_NONE};
        let name = self.job.name.clone();
        let builtin = self.job.pack.as_deref() == Some(xherd_flow::BUILTIN);
        if !builtin || self.job.flow.as_deref() != Some(FLOW_AUTO) {
            return Err(refuse(
                "not_triage",
                format!("{name} does not run the auto flow"),
            ));
        }
        let gate_reason = match &self.job.gate {
            Some(Gate::FlowPick { pack, flow, reason })
                if pack == pack_name && flow == flow_name =>
            {
                Some(reason.clone())
            }
            _ => None,
        };
        let waits = matches!(self.job.gate, Some(Gate::FlowPick { .. }));
        // A pick whose switch is still pending is about to happen; one that
        // is lost (a restart before the stop) leaves the choice to the user.
        if self.pending_switch.is_some() && !waits {
            return Err(refuse(
                "already_picked",
                format!("{name} already has a flow: triage picked it"),
            ));
        }
        if next_status(self.job.status, Trigger::Promote).is_none() {
            return Err(refuse(
                "not_allowed",
                format!(
                    "{name} is {}: pick the flow when it waits for you, idles, is paused or failed",
                    self.job.status
                ),
            ));
        }
        if self.job.worktree_removed_at.is_some() {
            return Err(refuse(
                "worktree_removed",
                format!("{name}'s worktree was removed"),
            ));
        }
        let packs = self.env.packs.clone();
        let flow = packs
            .get(pack_name)
            .and_then(|p| p.flow(flow_name).map(|f| (p, f)));
        let Some((pack, flow)) = flow.filter(|_| flow_name != FLOW_AUTO && flow_name != FLOW_NONE)
        else {
            return Err(refuse(
                "unknown_flow",
                format!("{pack_name} has no flow {flow_name} to pick"),
            ));
        };
        let Some(stage) = flow.stages.first().map(|s| s.id.clone()) else {
            return Err(refuse("unknown_flow", format!("{flow_name} has no stage")));
        };
        let reason = gate_reason.unwrap_or_else(|| "the user chose it".to_string());
        let key = self.job.ticket_ref().to_string();
        let note = triage_note(&reason);
        let command = pack
            .command(
                self.runtime_name(),
                &flow.start,
                &[("key", &key), ("prompt", &note), ("commit", "")],
            )
            .map_err(|e| refuse("flow", e))?
            .trim_end()
            .to_string();
        self.job.triage = Some(xherd_core::job::TriagePick {
            pack: pack_name.to_string(),
            flow: flow_name.to_string(),
            reason: reason.clone(),
            by: xherd_core::job::PickedBy::User,
        });
        self.log(
            None,
            "triage-picked",
            Some(json!({"pack": pack_name, "flow": flow_name, "by": "user", "reason": reason})),
        )
        .await;
        self.job.pack = Some(pack_name.to_string());
        self.switch_flow(
            flow_name,
            &stage,
            command,
            stage_agents,
            fresh_checks,
            agents,
            "the user chose another flow",
        )
        .await;
        Ok(())
    }

    /// The tail shared by every flow switch (R5): drop the open commit
    /// proposals, end the session and restart the job at `stage` of `flow` in
    /// a new session that types `command`. The worktree, branch, done commits
    /// and `memory.md` stay.
    #[allow(clippy::too_many_arguments)]
    async fn switch_flow(
        &mut self,
        flow: &str,
        stage: &str,
        command: String,
        stage_agents: &BTreeMap<String, xherd_core::agent_def::StageAgent>,
        fresh_checks: &BTreeSet<String>,
        agents: &BTreeMap<String, xherd_core::agent_def::JobAgent>,
        drop_reason: &str,
    ) {
        let from = self.job.flow.clone();
        let open: Vec<String> = self
            .job
            .commits
            .iter()
            .filter(|c| matches!(c.status, CommitStatus::Proposed | CommitStatus::Approved))
            .map(|c| c.id.clone())
            .collect();
        for id in open {
            if let Some(c) = self.job.commits.iter_mut().find(|c| c.id == id) {
                c.status = CommitStatus::Dropped;
            }
            self.log(
                None,
                "commit-dropped",
                Some(json!({"id": id, "reason": drop_reason})),
            )
            .await;
            self.write_commit_progress(&id);
        }
        if self.job.status.is_live() {
            self.end_session().await;
        }
        self.job.gate = None;
        self.job.flow = Some(flow.to_string());
        self.job.stage = Some(stage.to_string());
        self.job.stage_agents = stage_agents.clone();
        self.job.fresh_checks = fresh_checks.clone();
        for (id, a) in agents {
            self.job
                .agents
                .entry(id.clone())
                .or_insert_with(|| a.clone());
        }
        self.pending_switch = None;
        self.job.ask_hold = None;
        self.job.pause_requested_at = None;
        self.resume_session = None;
        self.job.generation += 1;
        self.job.next_prompt = Some(command);
        self.write_instructions().await;
        self.job.fire(Trigger::Promote, self.now());
        self.log(
            None,
            "flow-switched",
            Some(json!({"from": from, "to": flow, "stage": stage})),
        )
        .await;
    }

    /// Remove the worktree once the teardown commands of the job's profile,
    /// as it is now, have succeeded (#362, R2-R5). They run off the actor, so
    /// this returns with the first one started.
    async fn request_removal(&mut self, skip: bool) -> Result<(), ActionError> {
        let state = self.job.teardown.as_ref().map(|s| s.state);
        if state == Some(SetupState::Running) && !skip {
            return Ok(());
        }
        // Succeeded before, and the removal failed: not run again (R3).
        if state == Some(SetupState::Done) {
            self.remove_worktree().await?;
            if let Some(s) = self.job.teardown.as_mut() {
                s.output = None;
            }
            return Ok(());
        }
        if skip {
            self.abort_teardown().await;
            let ran = self.job.teardown.take();
            if self.job.profile.is_some() {
                self.log(None, "teardown-skipped", None).await;
            }
            let res = self.remove_worktree().await;
            // The worktree stays: what teardown dropped must still be known,
            // so `Resume` runs setup again.
            if let (Err(e), Some(s)) = (&res, ran) {
                self.job.teardown = Some(Setup {
                    state: SetupState::Done,
                    step: None,
                    output: Some(e.message.clone()),
                    warnings: vec!["teardown was skipped".into()],
                    ..s
                });
            }
            return res;
        }
        let commands = match self.read_profile().await {
            Ok(p) => p.map(|p| p.teardown).unwrap_or_default(),
            Err(e) => {
                let why = "the profile cannot be read";
                self.fail_teardown(setup::Failure {
                    why: why.into(),
                    output: format!("{why}: {e}"),
                })
                .await;
                return Ok(());
            }
        };
        if commands.is_empty() {
            self.job.teardown = None;
            return self.remove_worktree().await;
        }
        let total = commands.len() as u32;
        if self
            .job
            .workdir
            .as_deref()
            .is_some_and(|wd| !Path::new(wd).exists())
        {
            self.job.teardown = Some(Setup {
                state: SetupState::Done,
                total,
                warnings: vec!["the worktree folder is gone: teardown did not run".into()],
                ..Setup::default()
            });
            return self.remove_worktree().await;
        }
        // Teardown may drop what a running action uses.
        self.stop_actions().await;
        self.job.teardown = Some(Setup {
            state: SetupState::Running,
            total,
            ..Setup::default()
        });
        self.teardown_steps = commands.into();
        self.log(None, "teardown-started", Some(json!({"steps": total})))
            .await;
        self.next_teardown_step().await;
        Ok(())
    }

    /// Nothing starts in a worktree while its resources are being dropped.
    fn refuse_during_teardown(&self) -> Result<(), ActionError> {
        if self.tearing_down() {
            return Err(refuse(
                "teardown_running",
                format!("{}: teardown is running", self.job.name),
            ));
        }
        Ok(())
    }

    fn tearing_down(&self) -> bool {
        self.job
            .teardown
            .as_ref()
            .is_some_and(|s| s.state == SetupState::Running)
    }

    /// A teardown the last daemon left running keeps the worktree: the user
    /// runs it again or removes without it (R4).
    async fn fail_interrupted_teardown(&mut self) {
        if !self.tearing_down() {
            return;
        }
        let why = "interrupted by a restart";
        self.fail_teardown(setup::Failure {
            why: why.into(),
            output: why.into(),
        })
        .await;
        self.commit(self.job.status).await;
    }

    /// Spawn the next teardown command; it comes back as
    /// `WorkResult::Teardown`.
    async fn next_teardown_step(&mut self) {
        let Some(line) = self.teardown_steps.pop_front() else {
            return;
        };
        if let Some(s) = self.job.teardown.as_mut() {
            s.index += 1;
            s.step = Some(line.clone());
        }
        self.teardown_run += 1;
        let (run, tx, generation) = (self.teardown_run, self.tx.clone(), self.job.generation);
        let argv = self
            .session_argv(vec!["sh".into(), "-c".into(), format!("exec 2>&1\n{line}")])
            .await;
        // No job token, and no port block: an ended job's is free again.
        let mut env = self.session_env(0, None);
        env.retain(|(k, _)| k != "XHERD_PORT_BASE");
        let wd = PathBuf::from(self.job.workdir.clone().unwrap_or_default());
        let command = setup::command(argv, env, wd, self.env.secrets.clone());
        self.teardown_task = Some(tokio::spawn(async move {
            let result = command.await;
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::Teardown { run, result },
            });
        }));
    }

    /// Kill the running teardown command and drop the ones left.
    async fn abort_teardown(&mut self) {
        if let Some(task) = self.teardown_task.take() {
            task.abort();
            let _ = task.await;
        }
        self.teardown_steps.clear();
        self.teardown_run += 1;
    }

    /// A teardown command ended: run the next, remove the worktree after the
    /// last, or keep it with the failed step and its output (R4).
    async fn teardown_step_done(&mut self, run: u64, result: Result<Vec<String>, setup::Failure>) {
        if run != self.teardown_run {
            return;
        }
        let before = self.job.status;
        let Some(state) = self
            .job
            .teardown
            .as_mut()
            .filter(|s| s.state == SetupState::Running)
        else {
            return;
        };
        match result {
            Ok(_) if !self.teardown_steps.is_empty() => self.next_teardown_step().await,
            Ok(_) => {
                state.state = SetupState::Done;
                state.step = None;
                self.log(None, "teardown-done", None).await;
                // Saved before the removal: a restart during it must not run
                // the commands again (R3).
                self.commit(before).await;
                if let Err(e) = self.remove_worktree().await {
                    if let Some(s) = self.job.teardown.as_mut() {
                        s.output = Some(e.message.clone());
                    }
                    self.log(
                        None,
                        "worktree-remove-failed",
                        Some(json!({"error": e.message})),
                    )
                    .await;
                    self.notify(
                        "error",
                        format!(
                            "{}: the worktree could not be removed: {}",
                            self.job.name, e.message
                        ),
                    );
                }
            }
            Err(f) => self.fail_teardown(f).await,
        }
        self.commit(before).await;
    }

    /// Keep the worktree over a teardown failure; the caller commits.
    async fn fail_teardown(&mut self, f: setup::Failure) {
        let s = self.job.teardown.get_or_insert_default();
        s.state = SetupState::Failed;
        s.output = Some(f.output);
        let step = s.step.clone().unwrap_or_default();
        // By number: a command may hold a token, and notices leave the machine.
        let at = match s.index {
            0 => String::new(),
            i => format!(" at step {i} of {}", s.total),
        };
        self.teardown_steps.clear();
        self.log(
            None,
            "teardown-failed",
            Some(json!({"step": step, "why": f.why})),
        )
        .await;
        self.notify(
            "error",
            format!("{}: teardown failed{at} ({})", self.job.name, f.why),
        );
    }

    /// R12: nothing runs in a worktree that goes away.
    async fn stop_actions(&mut self) {
        for id in self.running_action_ids() {
            self.stopping.insert(id.clone());
            let session = xherd_core::action::session_name(&self.job.name, &id);
            let (exit, output) = stop_action_session(self.env.driver.as_ref(), &session).await;
            self.action_ended(&id, exit, &output, true, None).await;
        }
    }

    /// Remove the agent's worktree (R14): `git worktree remove --force` as the
    /// agents' user, or `git worktree prune` when the folder is already gone.
    /// The branch, `workdir` and the record stay. Inline: the user waits.
    async fn remove_worktree(&mut self) -> Result<(), ActionError> {
        let (Some(wd), Some(repo)) = (self.job.workdir.clone(), self.job.repo.clone()) else {
            return Err(refuse(
                "no_workspace",
                format!("{} has no worktree", self.job.name),
            ));
        };
        let (wd, repo) = (PathBuf::from(wd), PathBuf::from(repo));
        self.stop_actions().await;
        let res = if wd.exists() {
            self.env.git.worktree_remove(&repo, &wd, true).await
        } else {
            self.env
                .git
                .run(&repo, &["worktree", "prune"])
                .await
                .map(drop)
        };
        res.map_err(|e| refuse("git", e.to_string()))?;
        self.job.worktree_removed_at = Some(self.now());
        self.log(
            None,
            "worktree-removed",
            Some(json!({"path": wd.to_string_lossy()})),
        )
        .await;
        Ok(())
    }

    async fn start(&mut self, port_base: u16) -> Result<(), ActionError> {
        let before = self.job.status;
        let now = self.now();
        if self.job.fire(Trigger::SlotFree, now).is_none() {
            return Err(refuse(
                "not_allowed",
                format!("{} is {}", self.job.name, self.job.status),
            ));
        }
        self.job.port_base = Some(port_base);
        // R7: the agent starts only after setup.
        if self.begin_setup().await {
            self.commit(before).await;
            return Ok(());
        }
        self.start_session(port_base, before).await
    }

    /// Launch the job's session and record how it went.
    async fn start_session(&mut self, port_base: u16, before: Status) -> Result<(), ActionError> {
        let res = self.launch(port_base).await;
        if let Err(e) = &res {
            self.revoke_tokens().await;
            self.job.fire(Trigger::SessionLost, self.now());
            self.log(None, "start-failed", Some(json!({"error": e.message})))
                .await;
            self.notify(
                "error",
                format!("{} could not start: {}", self.job.name, e.message),
            );
        } else {
            self.log(
                None,
                "session-started",
                Some(json!({"portBase": port_base})),
            )
            .await;
        }
        self.commit(before).await;
        res
    }

    /// Start the profile's copy and setup commands when the job still needs
    /// them (#340, R7), from the profile as it is now (R8). False: nothing to
    /// run, the session can start.
    async fn begin_setup(&mut self) -> bool {
        if self
            .job
            .setup
            .as_ref()
            .is_none_or(|s| s.state == SetupState::Done)
        {
            return false;
        }
        // No session runs: the session limit must not count an earlier one.
        self.job.session_since = None;
        let (copy, commands) = match self.read_profile().await {
            Ok(p) => p.map(|p| (p.copy, p.setup)).unwrap_or_default(),
            Err(e) => {
                let why = "the profile cannot be read";
                self.fail_setup(setup::Failure {
                    why: why.into(),
                    output: format!("{why}: {e}"),
                })
                .await;
                return true;
            }
        };
        self.setup_steps = (!copy.is_empty())
            .then_some(setup::Step::Copy(copy))
            .into_iter()
            .chain(commands.into_iter().map(setup::Step::Command))
            .collect();
        let total = self.setup_steps.len() as u32;
        let state = if total == 0 {
            SetupState::Done
        } else {
            SetupState::Running
        };
        self.job.setup = Some(Setup {
            state,
            total,
            ..Setup::default()
        });
        if total == 0 {
            return false;
        }
        self.log(None, "setup-started", Some(json!({"steps": total})))
            .await;
        self.next_setup_step().await;
        true
    }

    /// Spawn the next setup step; it comes back as `WorkResult::Setup`.
    async fn next_setup_step(&mut self) {
        let Some(step) = self.setup_steps.pop_front() else {
            return;
        };
        if let Some(s) = self.job.setup.as_mut() {
            s.index += 1;
            s.step = Some(step.name().to_string());
        }
        self.setup_run += 1;
        let (run, tx, generation) = (self.setup_run, self.tx.clone(), self.job.generation);
        let done = move |result| {
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::Setup { run, result },
            });
        };
        let due = matches!(step, setup::Step::Copy(_)) || self.setup_steps.is_empty();
        let (job, hooks) = (self.job.clone(), self.env.hook_files.clone());
        match step {
            setup::Step::Copy(entries) => {
                let copy = setup::copy(
                    self.env.settings.get().xherd_bin.clone(),
                    entries,
                    self.job.clone(),
                );
                let step = setup::with_hooks(copy, due, job, hooks);
                self.setup_task = Some(tokio::spawn(async move { done(step.await) }));
            }
            setup::Step::Command(line) => {
                let argv = self
                    .session_argv(vec!["sh".into(), "-c".into(), format!("exec 2>&1\n{line}")])
                    .await;
                // No job token: the commands are the user's, not the agent's.
                let env = self.session_env(self.job.port_base.unwrap_or_default(), None);
                let wd = PathBuf::from(self.job.workdir.clone().unwrap_or_default());
                let command = setup::command(argv, env, wd, self.env.secrets.clone());
                let step = setup::with_hooks(command, due, job, hooks);
                self.setup_task = Some(tokio::spawn(async move { done(step.await) }));
            }
        }
    }

    fn setting_up(&self) -> bool {
        self.job
            .setup
            .as_ref()
            .is_some_and(|s| s.state == SetupState::Running)
    }

    /// Stop the running setup step (cancel, pause): the next start runs
    /// setup again from the beginning. Waits for the task, which ends a
    /// command; a copy run in this process cannot be interrupted and may
    /// still be writing.
    async fn abort_setup(&mut self) {
        if let Some(task) = self.setup_task.take() {
            task.abort();
            let _ = task.await;
        }
        self.setup_steps.clear();
        self.setup_run += 1;
        if self.setting_up()
            && let Some(s) = self.job.setup.as_mut()
        {
            s.state = SetupState::Pending;
            s.step = None;
        }
    }

    /// A setup the last daemon left running is not run again by itself: the
    /// job fails and waits for Retry.
    async fn fail_interrupted_setup(&mut self) {
        if !self.setting_up() {
            return;
        }
        let before = self.job.status;
        let why = "interrupted by a restart";
        let mut step = String::new();
        if let Some(s) = self.job.setup.as_mut() {
            s.state = SetupState::Failed;
            s.output = Some(why.to_string());
            step = s.step.clone().unwrap_or_default();
        }
        self.job.fire(Trigger::SessionLost, self.now());
        self.log(
            None,
            "setup-failed",
            Some(json!({"step": step, "why": why})),
        )
        .await;
        self.notify(
            "error",
            format!("{}: setup was {why}; press Resume", self.job.name),
        );
        self.commit(before).await;
    }

    /// A setup step ended: run the next, start the session after the last, or
    /// stop the job with the failed step and its output (R8).
    async fn setup_step_done(&mut self, run: u64, result: Result<Vec<String>, setup::Failure>) {
        let before = self.job.status;
        if run != self.setup_run || before != Status::Running {
            return;
        }
        let Some(state) = self
            .job
            .setup
            .as_mut()
            .filter(|s| s.state == SetupState::Running)
        else {
            return;
        };
        match result {
            Ok(warnings) => {
                state.warnings.extend(warnings);
                if !self.setup_steps.is_empty() {
                    self.next_setup_step().await;
                    self.commit(before).await;
                    return;
                }
                state.state = SetupState::Done;
                state.step = None;
                self.log(None, "setup-done", None).await;
                let port_base = self.job.port_base.unwrap_or_default();
                // The failure is on the job and notified: nobody to answer.
                let _ = self.start_session(port_base, before).await;
            }
            Err(f) => {
                self.fail_setup(f).await;
                self.commit(before).await;
            }
        }
    }

    /// Stop the job over a setup failure; the caller commits.
    async fn fail_setup(&mut self, f: setup::Failure) {
        let s = self.job.setup.get_or_insert_default();
        s.state = SetupState::Failed;
        s.output = Some(f.output);
        let step = s.step.clone().unwrap_or_default();
        self.setup_steps.clear();
        self.job.fire(Trigger::SessionLost, self.now());
        self.log(
            None,
            "setup-failed",
            Some(json!({"step": step, "why": f.why})),
        )
        .await;
        // By number: a command may hold a token, and notices leave the machine.
        let at = match self.job.setup.as_ref() {
            Some(s) if s.index > 0 => format!(" at step {} of {}", s.index, s.total),
            _ => String::new(),
        };
        self.notify(
            "error",
            format!("{}: setup failed{at} ({})", self.job.name, f.why),
        );
    }

    async fn launch(&mut self, port_base: u16) -> Result<(), ActionError> {
        // A session that starts on a stage other than its agent's (the job
        // moved on in a running session) starts on the stage's agent.
        if let Some(stage) = self.job.stage.clone() {
            self.switch_agent(&stage).await;
        }
        let argv = self
            .job
            .launch
            .clone()
            .filter(|a| !a.is_empty())
            .ok_or_else(|| refuse("no_launch", "no runtime command to start"))?;
        let resume = self.runtime_kit().and_then(|k| k.resume.clone());
        // An ACP agent resumes through `session/load` (the driver's `resume`),
        // takes no prompt on its launch line and has no resume arguments.
        let acp = self.job.driver == xherd_core::job::Driver::Acp;
        let acp_resume = if acp {
            self.resume_session.take()
        } else {
            None
        };
        let argv = match (self.resume_session.take(), &resume) {
            _ if acp => {
                self.prompt_on_launch = false;
                argv
            }
            (Some(id), Some(r)) => match self
                .provider_resumer(r)
                .await
                .argv(&id, &xherd_core::runner::agent_env)
                .await
            {
                Some(extra) => {
                    self.resume_unconfirmed = true;
                    self.chat_resumed = true;
                    // A continued session takes its prompt from `promptEnv`
                    // or the resume `promptArgs` when the runtime has them,
                    // else it is typed.
                    let prompt = self.job.next_prompt.as_deref();
                    let env = prompt.and_then(|p| r.0.prompt_env_argv(&id, p));
                    let args = prompt.and_then(|p| r.0.prompt_argv(p));
                    self.prompt_on_launch = env.is_some() || args.is_some();
                    env.unwrap_or_default()
                        .into_iter()
                        .chain(argv)
                        .chain(extra)
                        .chain(args.unwrap_or_default())
                        .collect()
                }
                None => self.with_launch_prompt(argv),
            },
            _ => self.with_launch_prompt(argv),
        };
        // Before the token: a refused spawn leaves nothing behind. An ACP job
        // has no env file path (its driver starts the agent itself).
        let argv = if acp {
            argv
        } else {
            self.provider_argv(argv).await?
        };
        self.revoke_tokens().await;
        let token = mint_token(
            &self.env.store,
            TOKEN_JOB,
            Some(&self.job.id),
            &[SCOPE_HOOKS, SCOPE_XAP, SCOPE_CREDENTIAL],
            self.now(),
        )
        .await
        .map_err(|e| refuse("store", e.to_string()))?;
        let mut ctx = self.ctx();
        ctx.env = self.session_env(port_base, Some(token));
        ctx.resume = acp_resume;
        self.apply_mcp_allow().await;
        self.env
            .driver
            .start(&ctx, &self.session_argv(argv).await)
            .await
            .map_err(|e| refuse("driver", e.0))?;
        self.job.session_since = Some(self.now());
        Ok(())
    }

    fn action_runs(&self, id: &str) -> bool {
        use xherd_core::action::ActionState;
        self.job.actions.iter().any(|a| {
            a.def.id == id && matches!(&a.last, Some(r) if r.state == ActionState::Running)
        })
    }

    /// Run an action for the user (R9–R11, R14, R17): its own tmux session in
    /// the action's folder, with the job's environment but no token (R10).
    async fn run_action(
        &mut self,
        id: &str,
        approve: bool,
        port_base: Option<u16>,
    ) -> Result<(), ActionError> {
        use xherd_core::action;
        if !self.env.settings.get().job_actions {
            return Err(refuse("actions_off", "job actions are switched off"));
        }
        let before = self.job.status;
        let plan = action::may_run(&self.job, id, approve)?;
        let wd = self.workdir()?;
        cwd_inside(&wd, &plan.def.cwd)?;
        let cwd = wd.join(&plan.def.cwd);
        if !cwd.is_dir() {
            return Err(refuse(
                "cwd_missing",
                format!("the folder `{}` does not exist", plan.def.cwd),
            ));
        }
        let base = self
            .job
            .port_base
            .or(port_base)
            .ok_or_else(|| refuse("no_ports", "the job holds no port block"))?;
        let session = action::session_name(&self.job.name, id);
        // A dead pane left by an earlier run that was never captured.
        if let Err(e) = self.env.driver.stop_session(&session).await {
            tracing::warn!(job = %self.job.name, %session, "{}", e);
        }
        let mut ctx = self.ctx();
        ctx.workdir = cwd;
        ctx.env = self.session_env(base, None);
        let argv = self
            .session_argv(vec!["sh".into(), "-lc".into(), plan.def.run.clone()])
            .await;
        self.env
            .driver
            .start_action(&ctx, &session, &argv, ACTION_HISTORY_LINES)
            .await
            .map_err(|e| refuse("driver", e.0))?;
        self.job.port_base = Some(base);
        let now = self.now();
        action::on_started(&mut self.job, id, now, plan.store_approval.clone());
        if plan.store_approval.is_some() {
            self.log(None, "action-approved", Some(json!({"id": id})))
                .await;
        }
        self.log(
            None,
            "action-run",
            Some(json!({"id": id, "run": plan.def.run, "cwd": plan.def.cwd})),
        )
        .await;
        self.commit(before).await;
        Ok(())
    }

    /// The sessions of this job's actions that its state does not list as
    /// running (a removed action, a stale run) are killed at start. A session
    /// whose id part holds `-act-` may belong to a job named like that, so it
    /// is left alone (R12).
    fn kill_unknown_actions(&self, alive: &[String]) {
        let known: BTreeSet<String> = self
            .job
            .actions
            .iter()
            .filter(|a| matches!(&a.last, Some(r) if r.state == xherd_core::action::ActionState::Running))
            .map(|a| xherd_core::action::session_name(&self.job.name, &a.def.id))
            .collect();
        let prefix = xherd_core::action::session_name(&self.job.name, "");
        for session in alive {
            let Some(id) = session.strip_prefix(&prefix) else {
                continue;
            };
            if id.is_empty() || id.contains("-act-") || known.contains(session) {
                continue;
            }
            let (driver, session) = (self.env.driver.clone(), session.clone());
            tokio::spawn(async move {
                if let Err(e) = driver.stop_session(&session).await {
                    tracing::warn!(session, error = %e, "unknown action session not killed");
                }
            });
        }
    }

    /// The tick of the running actions: a dead pane, a living one, or a session
    /// that is gone, each answered as a `WorkResult` (R11, R13).
    fn check_actions(&self) {
        use xherd_core::action::ActionState;
        let running = self
            .job
            .actions
            .iter()
            .filter(|a| matches!(&a.last, Some(r) if r.state == ActionState::Running))
            .filter(|a| !self.stopping.contains(&a.def.id));
        for a in running {
            let id = a.def.id.clone();
            let session = xherd_core::action::session_name(&self.job.name, &id);
            let (driver, tx, generation) = (
                self.env.driver.clone(),
                self.tx.clone(),
                self.job.generation,
            );
            tokio::spawn(async move {
                let result = match driver.action_status(&session).await {
                    Ok(Some(st)) if st.dead => WorkResult::ActionEnded {
                        id,
                        exit: st.exit,
                        output: driver
                            .action_history(&session, crate::actions::MAX_LOG_BYTES)
                            .await
                            .unwrap_or_default(),
                        stopped: false,
                        restart: None,
                    },
                    Ok(Some(_)) => WorkResult::ActionAlive { id },
                    Ok(None) => WorkResult::ActionGone { id },
                    Err(_) => return,
                };
                let _ = tx.send(Msg::WorkDone { generation, result });
            });
        }
    }

    /// An action's command ended by itself: keep its output (R13), record the
    /// exit (R11, R17) and free the dead session. A second report of the same
    /// end (two ticks in flight) is ignored.
    async fn action_ended(
        &mut self,
        id: &str,
        exit: Option<i32>,
        output: &str,
        stopped: bool,
        restart: Option<bool>,
    ) {
        use xherd_core::action;
        self.stopping.remove(id);
        if !self.action_runs(id) {
            return;
        }
        let before = self.job.status;
        if let Err(e) = crate::actions::write_log(&self.env.paths, &self.job.id, id, output) {
            tracing::warn!(job = %self.job.name, action = id, error = %e, "action log not written");
        }
        let session = action::session_name(&self.job.name, id);
        if let Err(e) = self.env.driver.stop_session(&session).await {
            tracing::warn!(job = %self.job.name, %session, "{}", e);
        }
        let now = self.now();
        match exit {
            Some(code) if !stopped => action::on_exited(&mut self.job, id, now, code),
            _ => action::on_stopped(&mut self.job, id, now, exit),
        }
        self.log(None, "action-exited", Some(json!({"id": id, "code": exit})))
            .await;
        self.commit(before).await;
        if let Some(approve) = restart
            && let Err(e) = self.run_action(id, approve, None).await
        {
            self.log(
                None,
                "action-restart-failed",
                Some(json!({"id": id, "error": e.message})),
            )
            .await;
        }
    }

    fn running_action_ids(&self) -> Vec<String> {
        self.job
            .actions
            .iter()
            .filter(|a| self.action_runs(&a.def.id))
            .map(|a| a.def.id.clone())
            .collect()
    }

    /// Stop and Restart apply to a running action only.
    fn require_running_action(&self, id: &str) -> Result<(), ActionError> {
        if !self.job.actions.iter().any(|a| a.def.id == id) {
            return Err(refuse("action_unknown", format!("no action `{id}`")));
        }
        if !self.action_runs(id) {
            return Err(refuse("action_not_running", format!("`{id}` does not run")));
        }
        Ok(())
    }

    /// Start stopping a running action (R11): Ctrl-C now, the rest (wait,
    /// capture, kill) in the background; the result arrives as `ActionEnded`.
    /// Nothing happens when a stop is already under way.
    async fn begin_stop(&mut self, id: &str, restart: Option<bool>) {
        if !self.stopping.insert(id.to_string()) {
            return;
        }
        self.log(None, "action-stop", Some(json!({"id": id}))).await;
        let session = xherd_core::action::session_name(&self.job.name, id);
        let (driver, tx, generation) = (
            self.env.driver.clone(),
            self.tx.clone(),
            self.job.generation,
        );
        let id = id.to_string();
        tokio::spawn(async move {
            let (exit, output) = stop_action_session(driver.as_ref(), &session).await;
            let result = WorkResult::ActionEnded {
                id,
                exit,
                output,
                stopped: true,
                restart,
            };
            let _ = tx.send(Msg::WorkDone { generation, result });
        });
    }

    /// The environment of a session of this job: `XHERD_*` (the job token only
    /// when given) and the agents' `PATH` with xherd's directory in front.
    fn session_env(&self, port_base: u16, token: Option<String>) -> Vec<(String, String)> {
        let s = self.env.settings.get();
        let mut env = vec![
            ("XHERD_ENV".into(), "1".into()),
            ("XHERD_BIN".into(), s.xherd_bin.clone()),
            ("XHERD_URL".into(), s.xherd_url.clone()),
            ("XHERD_JOB_ID".into(), self.job.id.clone()),
        ];
        if let Some(token) = token {
            env.push(("XHERD_JOB_TOKEN".into(), token));
        }
        env.push(("XHERD_PORT_BASE".into(), port_base.to_string()));
        // The prompts call plain `xherd …`: a command with a variable in it
        // cannot be checked by the runtime and asks every time.
        if let Some(path) = agent_path(&s.xherd_bin) {
            env.push(("PATH".into(), path));
        }
        env
    }

    /// `argv` with the pending `next_prompt` on it, for a runtime that takes
    /// its first prompt at launch (`promptArgs`); else `argv` as it is.
    fn with_launch_prompt(&mut self, argv: Vec<String>) -> Vec<String> {
        let args = self
            .runtime_kit()
            .map(|k| k.prompt_args.clone())
            .unwrap_or_default();
        let extra = self
            .job
            .next_prompt
            .as_deref()
            .and_then(|p| xherd_plugin::runtime::Terminal::prompt_argv(&args, p));
        self.prompt_on_launch = extra.is_some();
        match extra {
            Some(extra) => argv.into_iter().chain(extra).collect(),
            None => argv,
        }
    }

    /// Write the job's pre-approved MCP tools into the runtime's settings file
    /// (R3, R4): the union of the current agent's and the profile's `mcpTools`,
    /// only for a runtime whose manifest has `mcpAllow` and a mode of `edits`
    /// or `auto` (the mode is final here: after the profile ceiling). Run at
    /// every session start, so a changed mode or agent applies from the next
    /// one. A runtime without `mcpAllow` gets nothing written and a warning
    /// (R5); a failure is logged and shown as the warning, never a refusal.
    async fn apply_mcp_allow(&mut self) {
        use xherd_core::permission::PermissionMode;
        let Some(wd) = self.job.workdir.clone() else {
            return;
        };
        let mut tools = self
            .job
            .agent()
            .map(|a| a.mcp_tools.clone())
            .unwrap_or_default();
        if let Some(p) = self.profile().await {
            tools.extend(p.mcp_tools);
        }
        tools.sort();
        tools.dedup();
        let support = self
            .runtime_kit()
            .and_then(|k| k.terminal.as_ref())
            .and_then(|t| Some((t.mcp_allow.clone()?, t.hooks.clone()?)));
        let Some((allow, hooks)) = support else {
            self.job.mcp_warning = (!tools.is_empty()).then(|| {
                format!(
                    "{} cannot pre-approve MCP tools: mcpTools is ignored",
                    self.runtime_name()
                )
            });
            return;
        };
        let target = match self.job.permission_mode.unwrap_or_default() {
            PermissionMode::Edits | PermissionMode::Auto => tools,
            PermissionMode::Ask | PermissionMode::All => Vec::new(),
        };
        self.job.mcp_warning = match write_mcp_allow(Path::new(&wd), &hooks, &allow.rule, &target)
            .await
        {
            Ok(()) => None,
            Err(e) => {
                tracing::warn!(agent = %self.job.name, error = %e, "MCP allow list not written");
                Some(format!("MCP tools not pre-approved: {e}"))
            }
        };
    }

    /// The argv of a new session: the runtime in the agents' PATH (R-1203),
    /// wrapped in `xherd toolchain exec` when the worktree's version files ask
    /// for tools (R-652). The plan is written at every start, so version files
    /// edited since count.
    /// `launch` with the job's provider env in front (R7, R8), for a spawn
    /// of the agent's runtime; an unavailable connection refuses the spawn.
    /// The provider is the current agent's, else the job's own.
    /// The provider connection of the agent that runs now, else the job's; the
    /// model is always the job's, which an agent switch sets and the user may
    /// change since. An ACP job takes no provider.
    fn provider_choice(&self) -> (Option<String>, Option<String>) {
        let provider = match self.job.agent() {
            _ if self.job.driver == xherd_core::job::Driver::Acp => None,
            Some(a) => a.provider.clone(),
            None => self.job.provider.clone(),
        };
        (provider, self.job.model.clone())
    }

    /// `r` with its export behind the provider's launcher, so a runtime that
    /// reads its key from the env can run it (R8). Without a provider, or when
    /// the connection is unavailable (the spawn is refused elsewhere), the
    /// export runs as it is.
    async fn provider_resumer(&self, r: &crate::Resumer) -> crate::Resumer {
        let (provider, model) = self.provider_choice();
        let p = self
            .env
            .providers
            .parts(
                &self.job.id,
                provider.as_deref(),
                self.runtime_name(),
                model.as_deref(),
            )
            .await
            .unwrap_or_default();
        r.launched(p.prefix, p.args)
    }

    async fn provider_argv(&self, launch: Vec<String>) -> Result<Vec<String>, ActionError> {
        let (provider, model) = self.provider_choice();
        self.env
            .providers
            .wrap(
                &self.job.id,
                provider.as_deref(),
                self.runtime_name(),
                model.as_deref(),
                launch,
            )
            .await
    }

    async fn session_argv(&self, launch: Vec<String>) -> Vec<String> {
        let argv = self.toolchain_argv(launch).await;
        let xherd_bin = self.env.settings.get().xherd_bin.clone();
        agent_pane_argv(agent_path(&xherd_bin).as_deref(), argv)
    }

    async fn toolchain_argv(&self, launch: Vec<String>) -> Vec<String> {
        use xherd_plugin::toolchain::{PLAN_FILE, plan};
        let Some(wd) = self.job.workdir.as_deref().map(Path::new) else {
            return launch;
        };
        let settings = self.env.settings.get();
        let off = |n: &str| settings.disabled_plugins.iter().any(|d| d == n);
        if let Some(t) = self.runtime_kit().and_then(|k| k.trust.as_ref())
            && !off(self.runtime_name())
            && let Err(e) = t.ensure(wd).await
        {
            tracing::warn!(agent = %self.job.name, error = %e, "runtime trust not written");
        }
        let on: Vec<_> = self
            .env
            .toolchains
            .iter()
            .filter(|(n, _)| !off(n))
            .cloned()
            .collect();
        let p = plan(
            wd,
            &on,
            settings.toolchain_install,
            &settings.toolchain_defaults,
        );
        let file = wd.join(PLAN_FILE);
        if p.steps.is_empty() {
            let _ = std::fs::remove_file(&file);
            // A stale env file would keep a tool dir on `verify:`'s PATH (R5).
            let _ = std::fs::remove_file(wd.join(xherd_plugin::toolchain::ENV_FILE));
            return launch;
        }
        let json = serde_json::to_vec_pretty(&p).expect("json");
        if let Err(e) = xherd_core::paths::write_atomic(&file, &json, None) {
            tracing::warn!(agent = %self.job.name, error = %e, "toolchain plan not written; starting without it");
            return launch;
        }
        let mut argv = vec![
            self.env.settings.get().xherd_bin.clone(),
            "toolchain".into(),
            "exec".into(),
            "--".into(),
        ];
        argv.extend(launch);
        argv
    }

    async fn send(&mut self, text: &str, enters: u32) -> Result<(), ActionError> {
        if self.setting_up() {
            return Err(refuse(
                "setting_up",
                format!(
                    "{} is still being set up: it has no agent yet",
                    self.job.name
                ),
            ));
        }
        match self.job.status {
            Status::Blocked => {
                return Err(refuse(
                    "agent_blocked",
                    "the agent shows a dialog; answer it in the terminal first",
                ));
            }
            s if !s.is_live() => {
                return Err(refuse("not_live", format!("{} is {s}", self.job.name)));
            }
            _ => {}
        }
        self.env
            .driver
            .send(&self.ctx(), text, enters)
            .await
            .map_err(|e| refuse("driver", e.0))?;
        self.chat_log_prompt(text);
        self.next_delivery += 1;
        self.delivery = Some((self.next_delivery, false));
        self.watch_delivery(self.next_delivery);
        Ok(())
    }

    /// An ACP job has no transcript to read the prompts back from, so each
    /// prompt xherd sends is logged as the person's or xherd's message (R6).
    fn chat_log_prompt(&mut self, text: &str) {
        use xherd_core::chat::{ChatBody, Source};
        if self.job.driver != xherd_core::job::Driver::Acp {
            return;
        }
        let session = self.job.session.clone().unwrap_or_else(|| "acp".into());
        if self.chat.is_none() {
            self.chat = Some(self.new_chat_follow(&session));
        }
        let xherd = self
            .job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))
            .and_then(|p| p.install.get(self.runtime_name()))
            .is_some_and(|i| !i.prefix.is_empty() && text.trim_start().starts_with(&i.prefix));
        let body = ChatBody::User {
            text: text.to_string(),
            source: if xherd { Source::Xherd } else { Source::User },
        };
        self.chat_emit(&session, vec![(body, None)]);
    }

    fn watch_delivery(&self, delivery: u64) {
        let (tx, wait, generation) = (
            self.tx.clone(),
            self.env.settings.get().delivery_ack,
            self.job.generation,
        );
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = tx.send(Msg::WorkDone {
                generation,
                result: WorkResult::DeliveryTimeout { delivery },
            });
        });
    }

    // ---- approvals ---------------------------------------------------------------

    /// The open gate, if it is one the user can approve or change, and the
    /// agent stopped for it.
    fn gate_for_user(&self, parked_ok: bool) -> Result<Gate, ActionError> {
        let gate = self
            .job
            .gate
            .clone()
            .ok_or_else(|| refuse("no_gate", format!("{} has no open gate", self.job.name)))?;
        if let Gate::Question { .. } = gate {
            return Err(refuse(
                "no_gate",
                "the agent asked a question; answer it with `xherd send`",
            ));
        }
        if let Gate::FlowPick { .. } = gate {
            return Err(refuse(
                "use_pick_flow",
                "the flow is the user's choice: use `xherd pick-flow`, not approve",
            ));
        }
        match self.job.status {
            Status::WaitingInput | Status::Idle => Ok(gate),
            Status::Parked if parked_ok => Ok(gate),
            s => Err(refuse(
                "not_waiting",
                format!(
                    "{} is {s}; act on the gate once it stops there",
                    self.job.name
                ),
            )),
        }
    }

    /// Autonomy class of the open gate's stage (spec §6.3). `None`: unknown
    /// (flow `none`, a stage the pack does not declare), so a human decides.
    /// Pull-request rounds are always `human-only` (T1), whatever the pack
    /// says.
    fn gate_class(&self, gate: &Gate) -> Option<xherd_core::domain::Class> {
        use xherd_core::domain::{Class, Role};
        let pack = self.env.packs.get(self.job.pack.as_deref()?)?;
        let flow = pack.flow(self.job.flow.as_deref()?)?;
        let stage = match gate {
            Gate::Docs { stage, .. } => flow.stage(stage)?,
            Gate::Commit(_) => flow.commit_stage(self.job.stage.as_deref())?,
            _ => return None,
        };
        // Human-only by the pack (role `pr`). A stage the user marked human
        // comes back with stage assignments (D26).
        Some(if stage.role == Role::Pr {
            Class::HumanOnly
        } else {
            stage.class
        })
    }

    /// What autonomy would do with the open gate at a stop (R-110),
    /// whatever the status: callers check it (`try_auto_approve` at a stop,
    /// the mark in `commit()` while running). Reads the agent, the pack and
    /// the settings snapshot only.
    fn auto_check(&self) -> AutoCheck {
        use xherd_core::autonomy::{may_auto_approve, run_limit};
        if self.job.autonomy == xherd_core::autonomy::Autonomy::Ask || self.job.ask_hold.is_some() {
            return AutoCheck::No;
        }
        let Some(gate) = &self.job.gate else {
            return AutoCheck::No;
        };
        let Some(class) = self.gate_class(gate) else {
            return AutoCheck::No;
        };
        if !may_auto_approve(self.job.autonomy, class) {
            return AutoCheck::No;
        }
        let (label, held) = match gate {
            Gate::Docs {
                stage,
                needs_human,
                questions,
                asked,
                ..
            } => (
                stage.clone(),
                needs_human.clone().or_else(|| {
                    (!questions.is_empty() || !asked.is_empty())
                        .then(|| "the document has open questions".to_string())
                }),
            ),
            Gate::Commit(c) => (format!("commit {}", c.id), c.needs_human.clone()),
            _ => return AutoCheck::No,
        };
        if let Some(held) = held {
            return AutoCheck::Held(label, held);
        }
        if let Some(why) = run_limit(
            self.job.auto_in_row,
            self.env.settings.get().max_auto_approvals_in_row,
        ) {
            return AutoCheck::Limit(label, why);
        }
        AutoCheck::Approve { label, class }
    }

    /// Auto-approval (R-110, R-111): when the agent stops at a gate its class
    /// allows at the agent's autonomy level, approve it unless a tripwire
    /// holds it. The tripwires that look at the work (secrets, sensitive
    /// paths, diff size, scope, `verify:`, review findings) ran when the gate
    /// was opened and left `needs_human`; the run limit is checked here. This
    /// runs inline in the actor on the stop itself, so the gate cannot change
    /// meanwhile and a user message queued behind it is handled afterwards.
    async fn try_auto_approve(&mut self) {
        if !matches!(self.job.status, Status::WaitingInput | Status::Idle) {
            return;
        }
        let level = self.job.autonomy;
        let (label, class) = match self.auto_check() {
            AutoCheck::No => return,
            AutoCheck::Held(label, held) => {
                // Already shown as "Held:"; nothing more to say.
                self.log(None, "auto-held", Some(json!({"gate": label, "why": held})))
                    .await;
                return;
            }
            AutoCheck::Limit(label, why) => {
                // Make the reason visible on the gate, and say so once.
                match &mut self.job.gate {
                    Some(Gate::Docs { needs_human, .. }) => *needs_human = Some(why.clone()),
                    Some(Gate::Commit(c)) => c.needs_human = Some(why.clone()),
                    _ => {}
                }
                if let Some(Gate::Commit(c)) = &self.job.gate
                    && let Some(mine) = self.job.commits.iter_mut().find(|x| x.id == c.id)
                {
                    mine.needs_human = Some(why.clone());
                }
                self.job.generation += 1;
                // The caller's `notify_gate` says so, with `why` as the hold.
                self.log(None, "auto-held", Some(json!({"gate": label, "why": why})))
                    .await;
                let status = self.job.status;
                self.commit(status).await;
                return;
            }
            AutoCheck::Approve { label, class } => (label, class),
        };
        let before = self.job.status;
        let reason =
            format!("autonomy {level}: {label} is a {class:?} gate and no tripwire held it");
        // No notice on success (#135): Needs attention lists it (R-111).
        if let Err(e) = self
            .approve(Some(reason), &BTreeMap::new(), None, true)
            .await
        {
            self.log(
                None,
                "auto-approval-failed",
                Some(json!({"gate": label, "error": e.message})),
            )
            .await;
            self.notify(
                "error",
                format!(
                    "{}: could not approve {label} automatically: {}",
                    self.job.name, e.message
                ),
            );
            // That notice covers this gate: no `gate` notice for it too.
            self.notified_gate = self.job.gate.clone();
        }
        self.commit(before).await;
    }

    /// Change the autonomy level (R-109): rewrite `instructions.md`, and
    /// approve at once a gate the agent is already waiting at that the new
    /// level allows (no further stop would come).
    /// Rewrite `.xherd/instructions.md` from the job as it is now.
    async fn write_instructions(&self) {
        let Ok(wd) = self.workdir() else { return };
        let file = wd.join(".xherd").join("instructions.md");
        let extra = self.profile().await.and_then(|p| p.instructions);
        let off = self.env.settings.get().disabled_plugins.clone();
        let candidates = if self.job.flow.as_deref() == Some(xherd_core::new::FLOW_AUTO) {
            self.env
                .pack_gate
                .triage_candidates(&self.env.packs, self.runtime_name(), &off)
        } else {
            Vec::new()
        };
        if let Err(e) = xherd_core::paths::write_atomic(
            &file,
            xherd_core::new::instructions_md_triage(&self.job, extra.as_deref(), &candidates)
                .as_bytes(),
            None,
        ) {
            tracing::warn!(agent = %self.job.name, %e, "instructions.md not rewritten");
        }
    }

    /// The agent of `stage` takes over when the next session starts (D26,
    /// R39, R40): instructions and memory, skills, launch line, autonomy,
    /// mode and model become its own (the profile's ceilings still apply),
    /// and limits, budgets and the work log follow `current_agent`. A job the
    /// user attached an agent to by hand (`pinned`), a stage with no agent
    /// and the agent already in charge change nothing. Never called for a
    /// running session: only where a new one is about to start.
    async fn switch_agent(&mut self, stage: &str) {
        if self.job.pinned {
            return;
        }
        let Some(to) = self.job.stage_agents.get(stage).map(|s| s.agent.clone()) else {
            return;
        };
        if self.job.current_agent.as_deref() == Some(to.as_str()) {
            return;
        }
        let Some(new) = self.job.agents.get(&to).cloned() else {
            return;
        };
        let from = self.job.current_agent.clone();
        let profile = self.profile().await;
        let target = self
            .runtime_kit()
            .and_then(|k| k.terminal.as_ref())
            .cloned();
        // Skills: those of the agent leaving go, those of the one arriving
        // come (a repository's own folder is left alone).
        if let Some(wd) = self.job.workdir.clone().map(std::path::PathBuf::from) {
            let skills = target.as_ref().and_then(|t| t.skills.as_ref());
            if let Some(old) = from.as_ref().and_then(|f| self.job.agents.get(f)) {
                crate::skills::remove(&wd, skills, &old.skills).await;
            }
            let wanted: Vec<(String, Option<String>)> =
                new.skills.iter().map(|s| (s.name.clone(), None)).collect();
            let rt = self.runtime_name().to_string();
            match crate::skills::install(&self.env.skills, &wd, &rt, skills, &wanted).await {
                Ok(done) => {
                    if let Some(g) = self.job.agents.get_mut(&to) {
                        g.skills = done;
                    }
                }
                Err(e) => {
                    tracing::warn!(job = %self.job.name, error = %e.message, "skills not installed");
                    self.log(
                        None,
                        "skills-failed",
                        Some(json!({"agent": to, "error": e.message})),
                    )
                    .await;
                }
            }
        }
        // Autonomy, mode, model and launch: the agent's baked values under
        // the profile's ceilings as they are now.
        self.job
            .lowered
            .retain(|l| l.field != "autonomy" && l.field != "permissionMode");
        let want_autonomy = new.autonomy.unwrap_or(self.job.autonomy);
        let cap = profile.as_ref().and_then(|p| p.autonomy);
        let (autonomy, low) = xherd_core::resolve::ceiling(want_autonomy, cap);
        if let (true, Some(p)) = (low, &profile) {
            self.job.lowered.push(xherd_core::resolve::Lowered {
                field: "autonomy".into(),
                from: want_autonomy.to_string(),
                to: autonomy.to_string(),
                profile: p.name.clone(),
            });
        }
        if autonomy != self.job.autonomy {
            self.job.auto_in_row = 0;
        }
        self.job.autonomy = autonomy;
        let want_mode = new.permission_mode.or(self.job.permission_mode);
        self.job.model = new.model.clone();
        if let Some(want) = want_mode {
            let cap = profile.as_ref().and_then(|p| p.permission_mode);
            let (mode, low) = xherd_core::resolve::ceiling(want, cap);
            if let (true, Some(p)) = (low, &profile) {
                self.job.lowered.push(xherd_core::resolve::Lowered {
                    field: "permissionMode".into(),
                    from: want.to_string(),
                    to: mode.to_string(),
                    profile: p.name.clone(),
                });
            }
            self.job.permission_mode = Some(mode);
            let rebuilt = match (&target, low) {
                (Some(t), true) => crate::create::mode_launch(
                    t,
                    mode,
                    new.model.as_deref(),
                    self.env.settings.get().toolchain_install, // = running in the container
                )
                .ok(),
                _ => None,
            };
            match rebuilt {
                Some(l) => self.job.launch = Some(l),
                None if !new.launch.is_empty() => self.job.launch = Some(new.launch.clone()),
                None => {}
            }
        } else if !new.launch.is_empty() {
            self.job.launch = Some(new.launch.clone());
        }
        self.job.current_agent = Some(to.clone());
        self.write_instructions().await;
        let _ = self.env.sup.send(SupEvent::AgentChanged {
            id: self.job.id.clone(),
            agent: Some(to.clone()),
        });
        self.log(
            None,
            "agent-switch",
            Some(json!({"stage": stage, "from": from, "to": to})),
        )
        .await;
    }

    /// The stage the approved gate's next command starts, if it starts one.
    fn next_stage_of(&self, wd: &Path, gate: &Gate) -> Option<String> {
        let pack = self
            .job
            .pack
            .as_deref()
            .and_then(|p| self.env.packs.get(p))?;
        let facts = xherd_flow::approve::DirFacts {
            spec_dir: xherd_flow::approve::spec_dir(wd),
            tasks: &self.job.tasks,
        };
        xherd_flow::approve::next_stage(pack, &self.job, gate, &facts, false)
    }

    async fn set_autonomy(
        &mut self,
        level: xherd_core::autonomy::Autonomy,
    ) -> Result<(), ActionError> {
        if !level.selectable() {
            return Err(refuse(
                "autonomy_unavailable",
                "autonomy never is not available yet (v1.x, R-1209)",
            ));
        }
        if self.job.autonomy == level {
            return Ok(());
        }
        if let Some(p) = self.profile().await
            && let Some(cap) = p.autonomy
            && level > cap
        {
            return Err(above_profile(
                "autonomy",
                &level.to_string(),
                &cap.to_string(),
                &p.name,
            ));
        }
        self.job.lowered.retain(|l| l.field != "autonomy");
        self.job.autonomy = level;
        self.job.pinned = true;
        self.job.auto_in_row = 0;
        self.job.generation += 1;
        self.write_instructions().await;
        self.log(None, "autonomy", Some(json!({"level": level})))
            .await;
        let before = self.job.status;
        self.commit(before).await;
        // The agent learns the new level when its next session starts and
        // reads instructions.md; a running session keeps what it was told.
        self.try_auto_approve().await;
        self.notify_gate();
        Ok(())
    }

    /// Approve by content hash (R-104, R-106): ledger file first (fsync),
    /// then the database, then hand on the next command.
    async fn approve(
        &mut self,
        reason: Option<String>,
        expect: &std::collections::BTreeMap<String, String>,
        message: Option<String>,
        auto: bool,
    ) -> Result<(), ActionError> {
        let gate = self.gate_for_user(true)?;
        let wd = self.workdir().map_err(|e| refuse(e.code, e.message))?;
        let (label, files): (String, Vec<String>) = match &gate {
            Gate::Docs { stage, files, .. } => (
                stage.clone(),
                files.iter().map(|f| f.path.clone()).collect(),
            ),
            Gate::Commit(c) => (
                format!("commit {}", c.id),
                c.files.iter().map(|f| format!("./{f}")).collect(),
            ),
            _ => unreachable!("checked in gate_for_user"),
        };
        // Hash what is on disk now: that is what the user is approving.
        let mut approved = Vec::new();
        for f in &files {
            match inside(&wd, f).map(std::fs::read) {
                Some(Ok(bytes)) => approved.push((
                    f.clone(),
                    self.doc_sha256(&wd, f, &bytes),
                    Some(String::from_utf8_lossy(&bytes).into_owned()),
                )),
                // A commit may delete files.
                _ if matches!(gate, Gate::Commit(_)) => {
                    approved.push((f.clone(), "deleted".into(), None))
                }
                _ => {
                    return Err(refuse(
                        "doc_missing",
                        format!("{f} does not exist any more"),
                    ));
                }
            }
        }
        if let Some((f, _, _)) = approved
            .iter()
            .find(|(f, sha, _)| expect.get(f).is_some_and(|e| e != sha))
        {
            return Err(refuse(
                "changed_since_read",
                format!("{f} changed since you read it; read it again before approving"),
            ));
        }
        if let Gate::Docs { stage, .. } = &gate
            && stage == xherd_flow::pr_review::STAGE
        {
            self.publish_pr_decisions(&wd).await?;
        }
        let next = self.next_command(&wd, &gate)?;
        let now = self.now();
        let head = self.env.git.rev_parse(&wd, "HEAD").await.ok();
        let actor = if auto { "auto" } else { "user" };
        let lines: Vec<Value> = approved
            .iter()
            .map(|(file, sha, _)| {
                json!({"gate": label, "file": file, "sha256": sha, "actor": actor, "auto": auto,
                       "reason": reason, "at": now, "commit": head})
            })
            .collect();
        append_ledger(&wd, &lines).map_err(|e| refuse("ledger", e.to_string()))?;
        for (file, sha, text) in &approved {
            let row = xherd_store::Approval {
                job_id: self.job.id.clone(),
                file: file.clone(),
                sha256: sha.clone(),
                at: now,
                actor: actor.into(),
                auto,
                reason: reason.clone(),
            };
            let stored = self.env.store.insert_approval(row).await;
            let reviewed = match text {
                Some(t) if matches!(gate, Gate::Docs { .. }) => {
                    self.env.store.put_reviewed(&self.job.id, file, t).await
                }
                _ => Ok(()),
            };
            stored
                .and(reviewed)
                .map_err(|e| refuse("store", e.to_string()))?;
        }

        if let Gate::Commit(c) = &gate
            && let Some(mine) = self.job.commits.iter_mut().find(|x| x.id == c.id)
        {
            mine.status = CommitStatus::Approved;
        }
        // R9: a ship approved in a repository with no `origin` stops without
        // a push or a PR; the job page then offers a remote or a local finish.
        if let Gate::Docs { stage, .. } = &gate {
            let pack = self.job.pack.as_ref().and_then(|p| self.env.packs.get(p));
            if self.stage_role(pack, stage) == Some(xherd_core::domain::Role::Ship) {
                self.job.no_origin = !self.env.git.has_remote(&wd, "origin").await;
            }
        }
        self.job.gate = None;
        self.job.generation += 1;
        // A human approval restarts the run-limit count (R-120).
        self.job.auto_in_row = if auto { self.job.auto_in_row + 1 } else { 0 };
        self.log(
            None,
            "approval",
            Some(json!({"gate": label, "files": files, "reason": reason, "auto": auto, "next": next.as_ref().map(|n| &n.0)})),
        )
        .await;
        // xherd makes the approved commit itself; the agent only records it
        // (and fixes it when git refuses).
        if let Gate::Commit(c) = &gate {
            self.commit_for_user(&wd, &c.id, message).await;
        }
        // The next session starts on the next stage's agent (D26, R39).
        if (self.fresh_sessions_on() || self.job.status == Status::Parked)
            && next.is_some()
            && let Some(stage) = self.next_stage_of(&wd, &gate)
        {
            self.switch_agent(&stage).await;
        }
        match (self.job.status, next) {
            (Status::Parked, next) => {
                // The next session starts with it once a slot is free (R-028).
                self.job.next_prompt = next.map(|n| n.0);
                self.job.fire(Trigger::Unpark, now);
            }
            (_, Some((cmd, _))) if self.fresh_sessions_on() => {
                match self.fresh_session(&cmd).await {
                    Ok(()) => {
                        self.job.fire(Trigger::UserInput, now);
                    }
                    Err(e) => {
                        self.log(
                            None,
                            "hand-on-failed",
                            Some(json!({"next": cmd, "error": e.message})),
                        )
                        .await;
                        self.notify(
                            "delivery",
                            format!(
                                "{}: approved, but could not start a fresh session for {cmd:?}: {}",
                                self.job.name, e.message
                            ),
                        );
                    }
                }
            }
            // The approval stands even if typing fails; the user is told the command.
            (_, Some((cmd, enters))) => match self.send(&cmd, enters).await {
                Ok(()) => {
                    self.job.fire(Trigger::UserInput, now);
                }
                Err(e) => {
                    self.log(
                        None,
                        "hand-on-failed",
                        Some(json!({"next": cmd, "error": e.message})),
                    )
                    .await;
                    self.notify(
                        "delivery",
                        format!(
                            "{}: approved, but could not send {cmd:?}: {}",
                            self.job.name, e.message
                        ),
                    );
                }
            },
            (_, None) => {}
        }
        Ok(())
    }

    /// Commit the approved proposal with git: exactly its files and its
    /// message (as edited by the user), hooks included. On success the commit
    /// is `done` with its sha; on failure git's output goes to
    /// `.xherd/commit-error.txt` and the agent, which gets `/xherd:commit`
    /// next, fixes it. The approval stands either way.
    /// Accept the shared-memory proposal (spec §16.6): write `AGENTS.md` (and
    /// a `CLAUDE.md` that imports it) and commit both on the agent's branch,
    /// so they ship with its PR. The user's accept is the approval of exactly
    /// these files, as at a commit gate.
    async fn memory_accept(&mut self, edited: Option<String>) -> Result<(), ActionError> {
        let name = self.job.name.clone();
        let Some(p) = self.job.memory_proposal.clone() else {
            return Err(refuse(
                "no_proposal",
                format!("{name} has no memory proposal"),
            ));
        };
        if self.job.status == Status::Running {
            return Err(refuse(
                "not_allowed",
                format!("{name} is working; accept when it stops"),
            ));
        }
        // An open pull request does not block it: the commit goes on the
        // branch; `Daemon::memory_accept` pushes it afterwards when the
        // branch is already on origin, otherwise the ship step does.
        let wd = self.workdir()?;
        let mut text = match edited.filter(|t| !t.trim().is_empty()) {
            Some(t) => t,
            None => {
                let d = xherd_flow::xap::doc_path(&p.file, &wd)?;
                inside(&wd, &d)
                    .and_then(|f| std::fs::read_to_string(f).ok())
                    .ok_or_else(|| refuse("doc_missing", format!("{} is gone", p.file)))?
            }
        };
        if text.len() > xherd_flow::xap::MEMORY_MAX_BYTES {
            return Err(refuse("doc_schema", "AGENTS.md is over 64 KiB"));
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let mut writes = vec![("AGENTS.md", text)];
        let claude = std::fs::read_to_string(wd.join("CLAUDE.md")).ok();
        if let Some(c) = xherd_flow::memory::claude_md(claude.as_deref()) {
            writes.push(("CLAUDE.md", c));
        }
        let mut files = Vec::new();
        for (f, t) in writes {
            xherd_core::runner::write_file(&wd.join(f), t.as_bytes(), None)
                .await
                .map_err(|e| refuse("internal", format!("{f}: {e}")))?;
            files.push(f.to_string());
        }
        let message = format!(
            "{}\n\n{}",
            xherd_core::domain::MEMORY_COMMIT_SUBJECT,
            p.reason
        );
        let git = self.env.git.clone().with_timeout(Duration::from_secs(300));
        let sha = git.commit_paths(&wd, &files, &message).await.map_err(|e| {
            refuse(
                "commit_failed",
                format!("git refused the commit ({}): {e}", files.join(", ")),
            )
        })?;
        self.job.memory_proposal = None;
        // R6: xherd's own commit is listed (`Mnn`), so it is never taken for
        // one made outside xherd.
        let n = self
            .job
            .commits
            .iter()
            .filter_map(|c| c.id.strip_prefix('M')?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        self.job.commits.push(Commit {
            id: format!("M{:02}", n + 1),
            subject: xherd_core::domain::MEMORY_COMMIT_SUBJECT.into(),
            message: Some(message.clone()),
            files: files.clone(),
            status: CommitStatus::Done,
            tasks: vec![],
            sha: Some(sha.clone()),
            needs_human: None,
            pushed: None,
        });
        self.log(
            None,
            "memory-accepted",
            Some(json!({"sha": sha, "files": files})),
        )
        .await;
        Ok(())
    }

    /// *Commit my changes* (#296, R3–R6): commit exactly the chosen files of
    /// the "Your changes" set as a `Unn` row, which also keeps the commit from
    /// being listed as made outside xherd (R10). No session, no status change.
    async fn commit_changes(
        &mut self,
        files: &[String],
        subject: &str,
        accept: bool,
    ) -> Result<(), ActionError> {
        let name = self.job.name.clone();
        if matches!(self.job.status, Status::Running | Status::Queued) {
            return Err(refuse(
                "not_allowed",
                format!("{name} is {}: commit when it stops", self.job.status),
            ));
        }
        let wd = self.workdir()?;
        let message = subject.trim();
        if files.is_empty() || message.is_empty() {
            return Err(refuse("usage", "choose files and give a subject"));
        }
        let mut chosen = files.to_vec();
        chosen.sort();
        chosen.dedup();
        // Hooks (lint, tests) can take a while.
        let git = self.env.git.clone().with_timeout(Duration::from_secs(300));
        let git_err = |e: xherd_git::GitError| refuse("git", e.to_string());
        let entries = git.status(&wd).await.map_err(git_err)?;
        let set = xherd_core::changes::your_changes(
            entries.clone(),
            |e| &e.path,
            &self.job.commits,
            &self.job.tasks,
        );
        for f in &chosen {
            match set.iter().find(|e| &e.path == f) {
                None => {
                    return Err(refuse(
                        "not_changed",
                        format!("{f} is not one of your changes"),
                    ));
                }
                // `git add` would commit the conflict markers.
                Some(e) if e.kind == xherd_git::ChangeKind::Conflicted => {
                    return Err(refuse("not_allowed", format!("{f} has conflicts")));
                }
                Some(_) => {}
            }
        }
        // A merge is committed whole (R4): checked before anything is staged.
        if git.merge_in_progress(&wd).await {
            let left: Vec<&str> = entries
                .iter()
                .filter(|e| e.staged || e.kind == xherd_git::ChangeKind::Conflicted)
                .map(|e| e.path.as_str())
                .filter(|p| !chosen.iter().any(|c| c == p))
                .collect();
            if !left.is_empty() {
                return Err(refuse(
                    "not_allowed",
                    format!(
                        "a merge is in progress and also changes {}",
                        left.join(", ")
                    ),
                ));
            }
        }
        let guard = self.guardrails(&self.env.settings.get()).await;
        let mut hits: Vec<String> =
            xherd_core::tripwire::sensitive_summary(&chosen, &guard.sensitive_paths)
                .into_iter()
                .collect();
        hits.extend(
            self.diff_tripwires(&wd, &chosen, guard.max_diff_lines, "")
                .await
                .map_err(git_err)?,
        );
        if !accept && !hits.is_empty() {
            return Err(refuse("needs_accept", hits.join("; ")));
        }
        let error_file = wd.join(".xherd/commit-error.txt");
        let sha = match git.commit_paths(&wd, &chosen, message).await {
            Ok(sha) => sha,
            Err(e) => {
                let mut text = e.to_string();
                // "Nothing to commit" goes to stdout, which the error drops.
                if matches!(&e, xherd_git::GitError::Failed { stderr, .. } if stderr.is_empty()) {
                    text.push_str(
                        "no message: the chosen files may match the last commit, \
                         or a hook printed only to stdout",
                    );
                }
                let _ = xherd_core::paths::write_atomic(&error_file, text.as_bytes(), None);
                self.log(None, "commit-failed", Some(json!({"error": text})))
                    .await;
                return Err(refuse("commit_failed", text));
            }
        };
        // An error left for an approved proposal is the agent's to read.
        if !self
            .job
            .commits
            .iter()
            .any(|c| c.status == CommitStatus::Approved)
        {
            let _ = std::fs::remove_file(&error_file);
        }
        let id = xherd_core::domain::next_id(&self.job.commits, 'U');
        self.job.commits.push(Commit {
            id: id.clone(),
            subject: message.lines().next().unwrap_or_default().to_string(),
            message: Some(message.to_string()),
            files: chosen.clone(),
            status: CommitStatus::Done,
            tasks: vec![],
            sha: Some(sha.clone()),
            needs_human: None,
            pushed: None,
        });
        self.log(
            None,
            "commit-made",
            Some(json!({"id": id, "sha": sha, "files": chosen})),
        )
        .await;
        Ok(())
    }

    async fn commit_for_user(&mut self, wd: &Path, id: &str, edited: Option<String>) {
        let Some(i) = self.job.commits.iter().position(|c| c.id == id) else {
            return;
        };
        if let Some(m) = edited
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
        {
            self.job.commits[i].message = Some(m);
        }
        let c = self.job.commits[i].clone();
        let message = c.message.clone().unwrap_or_else(|| c.subject.clone());
        // Hooks (lint, tests) can take a while.
        let git = self.env.git.clone().with_timeout(Duration::from_secs(300));
        let error_file = wd.join(".xherd/commit-error.txt");
        match git.commit_paths(wd, &c.files, &message).await {
            Ok(sha) => {
                let _ = std::fs::remove_file(&error_file);
                self.job.commits[i].sha = Some(sha.clone());
                self.job.commits[i].status = CommitStatus::Done;
                self.write_commit_progress(id);
                self.log(None, "commit-made", Some(json!({"id": id, "sha": sha})))
                    .await;
            }
            Err(e) => {
                let text = e.to_string();
                let _ = xherd_core::paths::write_atomic(&error_file, text.as_bytes(), None);
                self.log(
                    None,
                    "commit-failed",
                    Some(json!({"id": id, "error": text})),
                )
                .await;
                self.notify(
                    "error",
                    format!(
                        "{}: git refused commit {id}; the agent will fix it",
                        self.job.name
                    ),
                );
            }
        }
    }

    /// Whether an approval replaces the session (R-023): fresh sessions are
    /// on and the agent follows a flow (R-024; flow `none` has no gates).
    /// Background tasks (also R-024) are not tracked yet.
    fn fresh_sessions_on(&self) -> bool {
        self.env.settings.get().fresh_sessions && self.job.pack.is_some()
    }

    /// Replace the runtime process in the agent window by a new session
    /// (`respawn-window`; other windows keep running, R-023). The command is
    /// typed on the new session's `session-start`, like a first prompt. The
    /// session keeps its environment and agent token.
    async fn fresh_session(&mut self, cmd: &str) -> Result<(), ActionError> {
        let argv = self
            .job
            .launch
            .clone()
            .filter(|a| !a.is_empty())
            .ok_or_else(|| refuse("no_launch", "no runtime command to start"))?;
        // Before the prompt is stored: a refused respawn changes nothing. An
        // ACP job takes no provider, as at its launch.
        let argv = if self.job.driver == xherd_core::job::Driver::Acp {
            argv
        } else {
            self.provider_argv(argv).await?
        };
        self.job.next_prompt = Some(cmd.to_string());
        let argv = self.with_launch_prompt(argv);
        self.apply_mcp_allow().await;
        self.env
            .driver
            .respawn(&self.ctx(), &self.session_argv(argv).await)
            .await
            .map_err(|e| refuse("driver", e.0))?;
        self.end_cards().await;
        self.delivery = None;
        self.job.session = None;
        self.job.session_since = Some(self.now());
        self.log(None, "fresh-session", Some(json!({"next": cmd})))
            .await;
        Ok(())
    }

    /// The pack's `resume` command for the agent's runtime; `None` for flow
    /// `none` or a pack without one.
    /// A resumed agent gets the pack's `resume` command (a pending next prompt
    /// wins, R-027) and, when the runtime still has the last conversation, a
    /// session that continues it. If the last resume of that kind never
    /// reached `session-start`, this one is a clean session instead.
    /// Pause (R-026). A live flow agent is asked for a handoff note with the
    /// pack's `handoff` command and paused at the stop that follows
    /// `handoff written` (or after `pauseTimeoutSec`); anything else, or a
    /// command that cannot be sent, pauses at once. Returns whether it waits.
    async fn begin_pause(&mut self) -> bool {
        let now = self.now();
        if self.job.pause_requested_at.is_some() {
            return true;
        }
        // During setup there is no agent to write a handoff.
        if !self.setting_up()
            && matches!(
                self.job.status,
                Status::Running | Status::Idle | Status::WaitingInput
            )
            && let Some(cmd) = self.pack_command("handoff")
        {
            let enters = self.enters_for(&cmd);
            match self.send(&cmd, enters).await {
                Ok(()) => {
                    self.job.pause_requested_at = Some(now);
                    return true;
                }
                Err(e) => {
                    self.notify(
                        "error",
                        format!(
                            "{}: could not ask for a handoff ({}); paused without one",
                            self.job.name, e.message
                        ),
                    );
                }
            }
        }
        if self.job.status.is_live() {
            self.end_session().await;
        }
        self.job.fire(Trigger::Pause, now);
        false
    }

    /// End the session of a pause that waited for a handoff.
    async fn finish_pause(&mut self, timed_out: bool) {
        let before = self.job.status;
        self.end_session().await;
        self.job.pause_requested_at = None;
        self.job.fire(Trigger::Pause, self.now());
        self.log(
            None,
            "user.pause",
            Some(json!({"handoff": !timed_out, "timedOut": timed_out})),
        )
        .await;
        if timed_out {
            let s = self.env.settings.get().pause_timeout.as_secs();
            self.notify(
                "limit",
                format!(
                    "{}: paused without a handoff note (none within {s} s)",
                    self.job.name
                ),
            );
        }
        self.commit(before).await;
    }

    /// `after_handoff_fresh`: a handoff note starts a fresh session from it
    /// (R-027), using the note up; Ask passes false, keeping the note and
    /// continuing the last conversation, since its question needs the context.
    async fn prepare_resume(&mut self, after_handoff_fresh: bool) {
        if self.job.next_prompt.is_none() {
            self.job.next_prompt = self.resume_command();
        }
        // After a handoff the next session starts fresh from the note (R-027).
        let handed_off = after_handoff_fresh
            && self.job.handoff_at.take().is_some()
            && self.env.settings.get().fresh_sessions;
        // ACP: the saved session id goes to the driver, which tries
        // `session/load` and falls back to a new session.
        if self.job.driver == xherd_core::job::Driver::Acp {
            self.resume_session = self.job.session.clone().filter(|_| !handed_off);
            return;
        }
        let resume = self.runtime_kit().and_then(|k| k.resume.clone());
        self.resume_session = match (&resume, &self.job.session) {
            (Some(r), Some(id)) if !handed_off && !self.resume_unconfirmed => {
                let r = self.provider_resumer(r).await;
                r.argv(id, &xherd_core::runner::agent_env)
                    .await
                    .map(|_| id.clone())
            }
            _ => None,
        };
    }

    /// A running job whose screen shows its runtime's usage-limit banner
    /// pauses until the limit should be over (#280 R2, R6): at the banner's
    /// reset time, else after `limitRetryMinutes`. Only a running agent is
    /// scanned (a stopped one's screen is its own text), and a job already
    /// waiting is not handled again. With `limitFallback` on and a usable
    /// fallback runtime the job moves there instead (R4). Returns whether it
    /// paused or moved.
    async fn limit_screen_seen(&mut self, screen: &str) -> bool {
        use xherd_core::limit::{Action, Facts, ResetFormat, decide, scan};
        use xherd_plugin::runtime::LimitResetFormat;
        if self.job.status != Status::Running || self.job.limit_wait.is_some() {
            return false;
        }
        let Some(t) = self.runtime_kit().and_then(|k| k.terminal.as_ref()) else {
            return false;
        };
        let patterns = t.limit_patterns.clone();
        let reset = t.limit_reset.as_ref().map(|r| {
            let f = match r.format {
                LimitResetFormat::Clock12 => ResetFormat::Clock12,
                LimitResetFormat::Clock24 => ResetFormat::Clock24,
                LimitResetFormat::Epoch => ResetFormat::Epoch,
                LimitResetFormat::Duration => ResetFormat::Duration,
            };
            (r.pattern.clone(), f)
        });
        let now = self.now();
        let reset = reset.as_ref().map(|(p, f)| (p.as_str(), *f));
        // The local offset costs a process: ask only once a banner is there.
        if scan(&patterns, reset, screen, now, 0).is_none() {
            return false;
        }
        let offset = local_utc_offset_secs().await;
        let Some(hit) = scan(&patterns, reset, screen, now, offset) else {
            return false;
        };
        let runtime = self.runtime_name().to_string();
        let s = self.env.settings.get();
        let fallback = self.job.agent().and_then(|a| a.fallback_runtime.clone());
        let mut facts = Facts {
            runtime: &runtime,
            fallback_on: s.limit_fallback.get(&runtime).copied().unwrap_or(false),
            moved: self.job.limit_move.is_some(),
            fallback: fallback.as_deref(),
            fallback_usable: true,
            reset_at: hit.reset_at,
            after_resume: self.limit_resumed,
            retry_minutes: s.limit_retry_minutes,
            now,
        };
        let action = match decide(&facts) {
            Action::Switch { to } => match self.ready_fallback(&to).await {
                Ok(ready) => {
                    self.limit_switch(&runtime, &to, &hit.line, hit.reset_at, ready)
                        .await;
                    return true;
                }
                Err(e) => {
                    // An unusable fallback is a wait, not an error (R6).
                    self.log(
                        None,
                        "limit-switch-failed",
                        Some(json!({"to": to, "error": e.message})),
                    )
                    .await;
                    facts.fallback_usable = false;
                    decide(&facts)
                }
            },
            wait => wait,
        };
        let Action::Wait {
            retry_at,
            from_banner,
        } = action
        else {
            return false;
        };
        let before = self.job.status;
        self.end_session().await;
        self.job.fire(Trigger::Pause, now);
        self.job.limit_wait = Some(xherd_core::limit::LimitWait {
            runtime: runtime.clone(),
            retry_at,
            reset_from_banner: from_banner,
        });
        self.log(
            None,
            "limit-reached",
            Some(json!({"runtime": runtime, "line": hit.line, "resetAt": hit.reset_at})),
        )
        .await;
        self.log(
            None,
            "limit-waiting",
            Some(json!({"runtime": runtime, "retryAt": retry_at, "resetFromBanner": from_banner})),
        )
        .await;
        let minutes = ((retry_at - now).max(0) + 59_999) / 60_000;
        self.notify(
            "limit",
            format!(
                "{} paused: {runtime} hit its usage limit; it tries again in about {minutes} min",
                self.job.name
            ),
        );
        self.commit(before).await;
        true
    }

    /// Ask the daemon to ready `to` for this job: its files and launch line.
    async fn ready_fallback(&self, to: &str) -> Result<LimitSwitchReady, ActionError> {
        let gone = || refuse("unavailable", "the daemon cannot switch the runtime");
        let (reply, answer) = oneshot::channel();
        self.env
            .limit_switch
            .send(LimitSwitchReq {
                job: self.job.clone(),
                to: to.to_string(),
                reply,
            })
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// Move a job that hit its limit to its fallback runtime in a fresh
    /// session (#280 R4): the old session ends, the job takes the new
    /// runtime, launch and model, and starts again through the queue.
    async fn limit_switch(
        &mut self,
        from: &str,
        to: &str,
        line: &str,
        reset_at: Option<i64>,
        ready: LimitSwitchReady,
    ) {
        let (before, now) = (self.job.status, self.now());
        self.end_session().await;
        self.job.fire(Trigger::Pause, now);
        self.job.runtime = Some(to.to_string());
        for (id, (model, launch)) in ready.agents {
            if let Some(a) = self.job.agents.get_mut(&id) {
                a.runtime = to.to_string();
                a.model = model;
                a.launch = launch;
            }
        }
        if let Some(a) = self.job.agent_mut() {
            a.skills = ready.skills;
        }
        // The model asked for was one of the old runtime's.
        self.job.requested_model = None;
        self.job.model = ready.model;
        self.job.launch = Some(ready.launch);
        // The old runtime's conversation means nothing to the new one.
        self.job.session = None;
        self.job.limit_move = Some(xherd_core::limit::LimitMove {
            from: from.to_string(),
            to: to.to_string(),
            at: now,
        });
        self.job.fire(Trigger::Resume, now);
        self.prepare_resume(true).await;
        self.log(
            None,
            "limit-reached",
            Some(json!({"runtime": from, "line": line, "resetAt": reset_at})),
        )
        .await;
        self.log(
            None,
            "limit-switched",
            Some(json!({"from": from, "to": to})),
        )
        .await;
        self.notify(
            "limit",
            format!(
                "{} moved from {from} to {to}: {from} hit its usage limit",
                self.job.name
            ),
        );
        self.commit(before).await;
    }

    /// A job leaving a limit wait (retry time or Resume): the wait is over and
    /// the next session is a fresh one on the same runtime (#280 R6).
    fn after_limit_wait(&mut self) {
        if self.job.limit_wait.take().is_some() {
            self.limit_resumed = true;
            self.resume_session = None;
        }
    }

    /// At the retry time a job paused by a limit resumes by itself.
    async fn limit_retry_due(&mut self) {
        let now = self.now();
        let Some(w) = self.job.limit_wait.as_ref() else {
            return;
        };
        if self.job.status != Status::Paused
            || w.retry_at > now
            || self.job.worktree_removed_at.is_some()
        {
            return;
        }
        let (before, runtime) = (self.job.status, w.runtime.clone());
        if self.job.fire(Trigger::Resume, now).is_none() {
            return;
        }
        self.prepare_resume(true).await;
        self.after_limit_wait();
        self.log(None, "limit-retry", Some(json!({"runtime": runtime})))
            .await;
        self.commit(before).await;
    }

    /// The agent's runtime plugin (agents from before the choice: Claude Code).
    fn runtime_name(&self) -> &str {
        self.job
            .runtime
            .as_deref()
            .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME)
    }

    fn runtime_kit(&self) -> Option<&crate::RuntimeKit> {
        self.env.runtimes.get(self.runtime_name())
    }

    fn resume_command(&self) -> Option<String> {
        self.pack_command("resume")
    }

    /// The pack's command `key` (`resume`, `prReview`…) for the agent's
    /// runtime; `None` for flow `none` or a pack without it.
    fn pack_command(&self, key: &str) -> Option<String> {
        self.pack_command_with(key, &[])
    }

    /// `pack_command` with template variables (`{base}`…) besides `{prefix}`.
    fn pack_command_with(&self, key: &str, vars: &[(&str, &str)]) -> Option<String> {
        let pack = self.env.packs.get(self.job.pack.as_deref()?)?;
        let runtime = self.runtime_name();
        pack.command(runtime, pack.commands.get(key)?, vars)
            .map_err(|e| tracing::warn!(agent = %self.job.name, key, error = %e, "no pack command"))
            .ok()
    }

    fn next_command(&self, wd: &Path, gate: &Gate) -> Result<Option<(String, u32)>, ActionError> {
        let Some(pack) = self.job.pack.as_deref().and_then(|p| self.env.packs.get(p)) else {
            return Ok(None);
        };
        let facts = xherd_flow::approve::DirFacts {
            spec_dir: xherd_flow::approve::spec_dir(wd),
            tasks: &self.job.tasks,
        };
        xherd_flow::approve::next_command(pack, &self.job, gate, &facts, false)
            .map_err(|e| refuse("flow", e))
    }

    async fn request_changes(&mut self, comment: &str) -> Result<(), ActionError> {
        if comment.trim().is_empty() {
            return Err(refuse("usage", "say what to change"));
        }
        let gate = self.gate_for_user(true)?;
        // Remember the documents as the user read them, so the UI can show
        // what the agent changed in answer (no version history is kept).
        if let (Gate::Docs { files, .. }, Ok(wd)) = (&gate, self.workdir()) {
            for f in files {
                if let Some(Ok(bytes)) = inside(&wd, &f.path).map(std::fs::read) {
                    let text = String::from_utf8_lossy(&bytes);
                    self.env
                        .store
                        .put_reviewed(&self.job.id, &f.path, &text)
                        .await
                        .map_err(|e| refuse("store", e.to_string()))?;
                }
            }
        }
        let text = xherd_flow::approve::changes_message(&gate, comment);
        // The revised gate may notify again, even if it comes back unchanged.
        self.notified_gate = None;
        let parked = self.job.status == Status::Parked;
        if parked {
            self.unpark_with(text).await;
        } else {
            self.send(&text, 1).await?;
        }
        // For the work log's rework count (spec §16.4): which gate it was.
        let label = match &gate {
            Gate::Docs { stage, .. } => stage.clone(),
            Gate::Commit(c) => format!("commit {}", c.id),
            _ => String::new(),
        };
        self.log(None, "change-request", Some(json!({"gate": label})))
            .await;
        if !parked {
            self.job.fire(Trigger::UserInput, self.now());
        }
        Ok(())
    }

    /// A message or change request for a parked agent (R-028): it gets a slot
    /// again and the text is typed when its next session starts, which
    /// continues the last conversation when the runtime can find it.
    async fn unpark_with(&mut self, text: String) {
        self.job.next_prompt = Some(text);
        self.job.fire(Trigger::Unpark, self.now());
        self.prepare_resume(true).await;
    }

    /// The approved task list (`task_docs`: the tasks stage's documents, or
    /// the `tasks.md` of the bugfix analysis, not its `spec.md`) has changed
    /// since (task progress and fix tasks aside, `doc_sha256`), while the
    /// agent is past that stage. In that stage the agent rewrites it on
    /// purpose and declares the gate itself.
    async fn approved_tasks_edited(&self, pack: Option<&Pack>) -> bool {
        let Some(flow) = pack.and_then(|p| p.flow(self.job.flow.as_deref().unwrap_or_default()))
        else {
            return false;
        };
        let Ok(wd) = self.workdir() else { return false };
        let stage = self.job.stage.as_deref().and_then(|s| flow.stage(s));
        if stage.is_some_and(|s| s.gates_tasks()) {
            return false;
        }
        let ever = self
            .env
            .store
            .approved_files(&self.job.id)
            .await
            .unwrap_or_default();
        for s in &flow.stages {
            for d in s.task_docs() {
                let Ok(path) = xherd_flow::xap::doc_path(d, &wd) else {
                    continue;
                };
                if !ever.contains(&path) {
                    continue;
                }
                let Some(bytes) = inside(&wd, &path).and_then(|p| std::fs::read(p).ok()) else {
                    continue;
                };
                let sha = xherd_flow::approve::doc_sha256(Some(flow), &wd, &path, &bytes);
                let approved = self.env.store.approved(&self.job.id, &path, &sha).await;
                if !approved.unwrap_or(true) {
                    return true;
                }
            }
        }
        false
    }

    /// The agent stopped without a declared gate: open one from the flow's
    /// documents if some exist unapproved (R-102) or changed since approved (R-107).
    async fn infer_gate(&mut self) {
        let packs = self.env.packs.clone();
        let Some(flow) = self
            .job
            .pack
            .as_deref()
            .and_then(|p| packs.get(p))
            .and_then(|p| p.flow(self.job.flow.as_deref().unwrap_or_default()))
        else {
            return;
        };
        let Ok(wd) = self.workdir() else { return };
        let ever = self
            .env
            .store
            .approved_files(&self.job.id)
            .await
            .unwrap_or_default();
        let mut seen = Vec::new();
        for s in &flow.stages {
            for d in s.docs() {
                let Ok(path) = xherd_flow::xap::doc_path(d, &wd) else {
                    continue;
                };
                let bytes = inside(&wd, &path).and_then(|p| std::fs::read(p).ok());
                let sha = bytes
                    .as_ref()
                    .map(|b| xherd_flow::approve::doc_sha256(Some(flow), &wd, &path, b));
                let questions = match &bytes {
                    Some(b) if path.ends_with(".md") => {
                        xherd_flow::questions::parse(&String::from_utf8_lossy(b))
                    }
                    _ => Vec::new(),
                };
                let approved = match &sha {
                    Some(h) => self
                        .env
                        .store
                        .approved(&self.job.id, &path, h)
                        .await
                        .unwrap_or(false),
                    None => false,
                };
                seen.push(xherd_flow::approve::DocSeen {
                    stage: s.id.clone(),
                    ever_approved: ever.contains(&path),
                    path,
                    sha256: sha,
                    approved,
                    questions,
                });
            }
        }
        if let Some((mut gate, reopened)) = xherd_flow::approve::infer_gate(flow, &seen) {
            // The agent did not declare this gate, so it could not say whether
            // a human is needed: autonomy never approves it (R-112).
            if let Gate::Docs { needs_human, .. } = &mut gate {
                *needs_human = Some(if reopened {
                    "an approved document was edited".into()
                } else {
                    "the agent did not declare this gate".into()
                });
            }
            let kind = if reopened {
                "gate-reopened"
            } else {
                "gate-inferred"
            };
            if let Gate::Docs { stage, .. } = &gate {
                self.job.stage = Some(stage.clone());
            }
            self.log(None, kind, Some(json!({"gate": gate}))).await;
            self.job.gate = Some(gate);
        }
    }

    // ---- ticks and async work --------------------------------------------------

    async fn on_tick(&mut self, t: TickKind) {
        let before = self.job.status;
        let now = self.now();
        let minutes = |m: u64| (m as i64) * 60_000;
        match t {
            TickKind::SessionCheck { alive, recover } => {
                // A job being set up has no session yet.
                if self.job.status.is_live() && !alive && !self.setting_up() {
                    // Here, not only in `commit`: an auto-resume keeps the job live.
                    self.end_cards().await;
                    self.revoke_tokens().await;
                    self.delivery = None;
                    // Waiting at a gate you can approve: park, which is what
                    // a long wait does (approving starts a fresh session).
                    let at_gate = self.job.status == Status::WaitingInput
                        && matches!(self.job.gate, Some(Gate::Docs { .. } | Gate::Commit(_)));
                    if recover && at_gate {
                        self.job.fire(Trigger::Park, now);
                        self.log(None, "parked", Some(json!({"why": "interrupted"})))
                            .await;
                        self.notify(
                            "recovery",
                            format!(
                                "{}: xherd restarted; approve the gate to continue",
                                self.job.name
                            ),
                        );
                    } else {
                        self.job.fire(Trigger::SessionLost, now);
                        // Every end of the session ends an Ask hold, also
                        // when it is resumed at once below (no `commit()`
                        // sees the error status in between).
                        self.job.ask_hold = None;
                        self.log(None, "session-lost", None).await;
                        if recover {
                            // Same as Resume: a new session reloads the state.
                            self.job.fire(Trigger::Resume, now);
                            self.prepare_resume(true).await;
                            self.notify(
                                "recovery",
                                format!("{}: xherd restarted; resuming", self.job.name),
                            );
                        } else {
                            // A session that vanishes while xherd runs is
                            // resumed by itself a couple of times per hour, so
                            // an agent is not stuck in error until someone
                            // notices; after that the Resume button is the way.
                            self.auto_resumes
                                .retain(|t| now - t < AUTO_RESUME_WINDOW_MS);
                            if self.auto_resumes.len() < AUTO_RESUMES {
                                self.auto_resumes.push(now);
                                self.job.fire(Trigger::Resume, now);
                                self.prepare_resume(true).await;
                                self.log(
                                    None,
                                    "auto-resume",
                                    Some(json!({"n": self.auto_resumes.len(), "of": AUTO_RESUMES})),
                                )
                                .await;
                                self.notify(
                                    "recovery",
                                    format!(
                                        "{}: terminal session disappeared; resuming ({}/{})",
                                        self.job.name,
                                        self.auto_resumes.len(),
                                        AUTO_RESUMES
                                    ),
                                );
                            } else {
                                self.notify(
                                    "recovery",
                                    format!(
                                        "{}: terminal session disappeared again; press Resume",
                                        self.job.name
                                    ),
                                );
                            }
                        }
                    }
                    self.commit(before).await;
                }
                // Actions outlive the agent's session: after a restart each
                // running one is adopted (alive or dead pane) or lost (R12).
                self.check_actions();
            }
            TickKind::IdleCheck => {
                let m = self.env.settings.get().idle_alert_minutes;
                if self.job.status == Status::Idle
                    && m > 0
                    && !self.job.idle_alerted
                    && now - self.job.status_since >= minutes(m)
                {
                    self.job.idle_alerted = true;
                    self.log(None, "idle-alert", None).await;
                    self.notify(
                        "idle",
                        format!("{} has been idle for {m} min", self.job.name),
                    );
                    self.commit(before).await;
                }
            }
            TickKind::SessionLimit => {
                let m = self.env.settings.get().max_session_minutes;
                if m > 0
                    && self.job.status.is_live()
                    && self.job.pause_requested_at.is_none()
                    && self
                        .job
                        .session_since
                        .is_some_and(|s| now - s >= minutes(m))
                {
                    self.log(None, "session-limit", Some(json!({"minutes": m})))
                        .await;
                    let waits = self.begin_pause().await;
                    self.notify(
                        "limit",
                        format!(
                            "{} {}: its session ran longer than {m} min",
                            self.job.name,
                            if waits {
                                "is being paused after a handoff"
                            } else {
                                "paused"
                            }
                        ),
                    );
                    self.commit(before).await;
                }
            }
            TickKind::ParkCheck => {
                let m = self.env.settings.get().gate_park_minutes;
                if self.job.status == Status::WaitingInput
                    && m > 0
                    && now - self.job.status_since >= minutes(m)
                {
                    self.end_session().await;
                    self.job.fire(Trigger::Park, now);
                    self.log(None, "parked", None).await;
                    self.commit(before).await;
                }
            }
            TickKind::ScreenScan => {
                self.limit_retry_due().await;
                self.drop_gone_permissions().await;
                if let Some(asked) = self.job.pause_requested_at
                    && self.job.status.is_live()
                    && now - asked >= self.env.settings.get().pause_timeout.as_millis() as i64
                {
                    self.finish_pause(true).await;
                }
                if self.job.status.is_live() {
                    let (driver, ctx, tx, generation) = (
                        self.env.driver.clone(),
                        self.ctx(),
                        self.tx.clone(),
                        self.job.generation,
                    );
                    let lines = self
                        .env
                        .settings
                        .get()
                        .screen_rules
                        .as_ref()
                        .map_or(40, |r| (r.last_lines as u32 * 4).max(40));
                    tokio::spawn(async move {
                        if let Ok(screen) = driver.capture(&ctx, lines).await {
                            let _ = tx.send(Msg::WorkDone {
                                generation,
                                result: WorkResult::Screen(screen),
                            });
                        }
                    });
                }
                self.chat_poll();
                self.check_actions();
            }
            TickKind::PrPoll => self.poll_pr(),
            TickKind::TodoTick => {}
        }
    }

    async fn on_work(&mut self, w: WorkResult) {
        match w {
            WorkResult::Setup { run, result } => self.setup_step_done(run, result).await,
            WorkResult::Teardown { run, result } => self.teardown_step_done(run, result).await,
            WorkResult::ActionEnded {
                id,
                exit,
                output,
                stopped,
                restart,
            } => {
                self.action_ended(&id, exit, &output, stopped, restart)
                    .await;
            }
            WorkResult::ActionAlive { id } => {
                let (before, now) = (self.job.status, self.now());
                if self.action_runs(&id) && xherd_core::action::on_alive(&mut self.job, &id, now) {
                    self.commit(before).await;
                }
            }
            WorkResult::ActionGone { id } => {
                if self.action_runs(&id) {
                    let (before, now) = (self.job.status, self.now());
                    xherd_core::action::on_lost(&mut self.job, &id, now);
                    self.log(None, "action-lost", Some(json!({"id": id}))).await;
                    self.commit(before).await;
                }
            }
            WorkResult::Screen(screen) => {
                if self.limit_screen_seen(&screen).await {
                    return;
                }
                // Only a running agent can be stuck on a failing command; a
                // stopped one's screen is its own text about the work.
                let scan = self.job.status == Status::Running || self.auth_screen_block;
                let line = scan
                    .then(|| xherd_core::git_auth::failing_screen_line(&screen))
                    .flatten();
                match line {
                    None => {
                        self.auth_screen_line = None;
                        if self.auth_screen_block {
                            self.git_access_ok().await;
                        }
                    }
                    Some(l) if self.auth_screen_line.as_deref() != Some(&l) => {
                        self.auth_screen_line = Some(l.clone());
                        if self.git_access_failed("screen", &l).await {
                            return;
                        }
                    }
                    Some(_) => {}
                }
                let settings = self.env.settings.get();
                let Some(rules) = settings.screen_rules.as_ref() else {
                    return;
                };
                let shown = rules.matching(&screen).is_some();
                self.chat_needs_terminal(shown);
                let event = match (shown, self.job.status == Status::Blocked) {
                    (true, false) => ReportEvent::Blocked,
                    (false, true) if self.job.screen_blocked => ReportEvent::Working,
                    _ => return,
                };
                let r = Report {
                    id: xherd_core::new_id(),
                    job_id: self.job.id.clone(),
                    event,
                    payload: json!({"message": "dialog on screen"}),
                    seq: self.job.last_daemon_seq + 1,
                    at: self.now(),
                };
                self.on_report(r, Origin::Daemon).await;
            }
            WorkResult::PrTemplates(Ok(list)) => {
                // Always written, empty included: "none" is an answer.
                let written = self.workdir().map_err(|e| e.message).and_then(|wd| {
                    let text = serde_json::to_string_pretty(&json!({"templates": list}))
                        .map_err(|e| e.to_string())?;
                    let dir = wd.join(xherd_flow::xap::SPEC_DIR);
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    xherd_core::paths::write_atomic(
                        &dir.join("pr-templates.json"),
                        text.as_bytes(),
                        None,
                    )
                    .map_err(|e| e.to_string())
                });
                if let Err(e) = written {
                    tracing::warn!(agent = %self.job.name, error = %e, "pr-templates.json not written");
                }
            }
            WorkResult::PrTemplates(Err(e)) => {
                tracing::warn!(agent = %self.job.name, error = %e, "PR templates lookup failed");
            }
            WorkResult::PrPoll(Ok((snap, comments))) => self.on_pr_poll(snap, comments).await,
            WorkResult::PrPoll(Err(e)) => {
                tracing::warn!(agent = %self.job.name, error = %e, "PR poll failed");
                self.log(None, "pr-poll-failed", Some(json!({"error": e})))
                    .await;
                self.git_access_failed("pr-poll", &e).await;
            }
            WorkResult::Usage { session, tokens } => self.on_usage(&session, tokens).await,
            WorkResult::ChatRead {
                session,
                file,
                offset,
                read,
            } => self.on_chat_read(session, file, offset, read).await,
            WorkResult::PermissionTimeout { pid } => {
                self.end_permission(&pid, xherd_core::chat::Resolution::TimedOut)
                    .await
            }
            WorkResult::BranchCommits {
                on_branch,
                found,
                seq,
                unpushed,
                push_known,
            } => {
                self.on_branch_commits(on_branch, found, seq, unpushed, push_known)
                    .await
            }
            WorkResult::PrLookup(Ok(None)) => self.git_access_ok().await,
            WorkResult::PrLookup(Ok(Some(url))) => {
                self.git_access_ok().await;
                let before = self.job.status;
                self.job.pr_url = Some(url.clone());
                self.seed_pr_baselines().await;
                self.log(None, "pr-found", Some(json!({"url": url}))).await;
                self.commit(before).await;
                self.after_ship().await;
            }
            WorkResult::PrLookup(Err(e)) => {
                tracing::warn!(agent = %self.job.name, error = %e, "PR lookup failed");
                self.log(None, "pr-lookup-failed", Some(json!({"error": e})))
                    .await;
                self.git_access_failed("pr-lookup", &e).await;
            }
            WorkResult::DeliveryTimeout { delivery } => match self.delivery {
                Some((d, false))
                    if d == delivery
                        && self.job.status.is_live()
                        && self.job.status != Status::Blocked =>
                {
                    tracing::info!(agent = %self.job.name, "delivery not acknowledged; pressing Enter again");
                    let _ = self.env.driver.send(&self.ctx(), "", 1).await;
                    self.delivery = Some((d, true));
                    self.log(None, "delivery-retry", None).await;
                    self.notify(
                        "delivery",
                        format!(
                            "{}: message not acknowledged; pressed Enter again",
                            self.job.name
                        ),
                    );
                }
                _ => {}
            },
        }
    }
}

/// Whether the agent's branch merges into the PR's base, worked out in the
/// worktree when the host cannot say (#75): fetch `origin`, then merge
/// `HEAD` into `origin/<base>` without touching any file. The base is the
/// host's, else the agent's own; `Unknown` when neither is known or git
/// cannot tell (a failed fetch included: stale refs would mislead).
async fn local_mergeable(
    git: &xherd_git::Git,
    wd: &Path,
    host_base: Option<&str>,
    agent_base: Option<&str>,
) -> xherd_core::pr::Mergeable {
    use xherd_core::pr::Mergeable;
    let Some(base) = xherd_core::pr::base_ref(host_base, agent_base) else {
        return Mergeable::Unknown;
    };
    if let Err(e) = git.fetch(wd, "origin").await {
        tracing::warn!(error = %e, "fetch for the merge check failed");
        return Mergeable::Unknown;
    }
    match git.merges_cleanly(wd, &base, "HEAD").await {
        Some(true) => Mergeable::Yes,
        Some(false) => Mergeable::No,
        None => Mergeable::Unknown,
    }
}

/// The file of a canonical document path, if it exists inside the worktree
/// (symlinks resolved).
pub(crate) fn inside(wd: &Path, doc: &str) -> Option<PathBuf> {
    let abs = wd
        .join(xherd_flow::xap::worktree_rel(doc))
        .canonicalize()
        .ok()?;
    (abs.starts_with(wd.canonicalize().ok()?) && abs.is_file()).then_some(abs)
}

/// Append to `.xherd/ledger/approvals.jsonl` and fsync (design §3.4).
fn append_ledger(wd: &Path, lines: &[Value]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = wd.join(".xherd/ledger");
    std::fs::create_dir_all(&dir)?;
    let mut buf = Vec::new();
    for l in lines {
        serde_json::to_writer(&mut buf, l)?;
        buf.push(b'\n');
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("approvals.jsonl"))?;
    f.write_all(&buf)?;
    f.sync_all()
}

/// A live change that would go past the repository profile's ceiling (R12a).
fn above_profile(what: &str, want: &str, cap: &str, profile: &str) -> ActionError {
    refuse(
        "above_profile",
        format!("{what} {want} is above what the profile {profile} allows ({cap})"),
    )
}

/// The PATH of an agent's pane: the folder of `xherd_bin`, then the agents'
/// PATH, not ours: the daemon's is the system's (R-1203). `None` when the
/// binary path is not absolute.
fn agent_path(xherd_bin: &str) -> Option<String> {
    let dir = Path::new(xherd_bin).parent().filter(|d| d.is_absolute())?;
    let old = xherd_core::runner::agent_env("PATH").unwrap_or_default();
    Some(
        format!("{}:{old}", dir.display())
            .trim_end_matches(':')
            .to_string(),
    )
}

/// `argv` run as `env PATH=<path> …`, outermost. tmux ignores a `-e PATH` for
/// a new pane and takes the daemon's PATH, which lacks the agents' folders
/// (`init.rs`), so the runtime would not be found.
fn agent_pane_argv(path: Option<&str>, argv: Vec<String>) -> Vec<String> {
    match path {
        None => argv,
        Some(p) => {
            let mut out = vec!["/usr/bin/env".to_string(), format!("PATH={p}")];
            out.extend(argv);
            out
        }
    }
}

/// Whether a gate or commit proposal under `pack` needs a valid `memory.md`:
/// the pack says so with `memoryNote` (R14a), whatever its name.
fn needs_memory_note(pack: Option<&Pack>) -> bool {
    pack.is_some_and(|p| p.memory_note == xherd_flow::MemoryNote::Required)
}

#[cfg(test)]
mod utc_offset_tests {
    use super::parse_utc_offset;

    #[test]
    fn date_z_output_is_read() {
        assert_eq!(parse_utc_offset("+0000"), Some(0));
        assert_eq!(parse_utc_offset("+0530"), Some(19_800));
        assert_eq!(parse_utc_offset("-0800"), Some(-28_800));
        for bad in ["", "0100", "+01", "+01:00", "+0a00"] {
            assert_eq!(parse_utc_offset(bad), None, "{bad}");
        }
    }
}

#[cfg(test)]
mod memory_note_tests {
    use super::*;

    #[test]
    fn the_pack_field_decides_not_the_name() {
        let mut p = xherd_flow::builtin();
        assert!(needs_memory_note(Some(&p)));
        p.memory_note = xherd_flow::MemoryNote::Off;
        assert!(!needs_memory_note(Some(&p)));
        p.name = "acme".into();
        p.memory_note = xherd_flow::MemoryNote::Required;
        assert!(needs_memory_note(Some(&p)));
        assert!(!needs_memory_note(None));
    }
}

#[cfg(test)]
mod agent_pane_tests {
    use super::*;

    #[test]
    fn agent_pane_puts_the_agents_path_outermost() {
        let argv = vec!["claude".to_string(), "--version".to_string()];
        let out = agent_pane_argv(Some("/usr/local/bin:/h/.local/bin"), argv.clone());
        assert_eq!(
            out,
            [
                "/usr/bin/env",
                "PATH=/usr/local/bin:/h/.local/bin",
                "claude",
                "--version"
            ]
        );
        assert_eq!(agent_pane_argv(None, argv.clone()), argv);
    }

    #[test]
    fn agent_pane_path_starts_with_the_xherd_folder() {
        let p = agent_path("/usr/local/bin/xherd").unwrap();
        assert!(p.starts_with("/usr/local/bin:"), "{p}");
        assert_eq!(agent_path("xherd"), None);
    }
}

#[cfg(test)]
mod pick_host_tests {
    use super::*;
    use xherd_core::config::{Credential, GitHost};

    fn hosts() -> Vec<Arc<xherd_plugin::host::Host>> {
        let d = tempfile::tempdir().unwrap();
        let reg = xherd_plugin::Registry::load(xherd_plugin::builtins(), d.path());
        ["github", "gitlab", "bitbucket"]
            .iter()
            .map(|n| {
                Arc::new(xherd_plugin::host::Host {
                    plugin: reg.get(n).unwrap().clone(),
                    ctx: xherd_plugin::Context::default(),
                })
            })
            .collect()
    }

    fn row(host: &str, provider: Option<&str>) -> GitHost {
        GitHost {
            host: host.into(),
            protocols: vec!["https".into()],
            credential: Credential::None,
            provider: provider.map(str::to_string),
            username: None,
            ca_file: None,
            prefer_https: false,
            prefer_ssh: false,
        }
    }

    #[test]
    fn a_host_plugin_without_a_token_uses_the_one_kept_for_the_remote() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("secrets.json");
        std::fs::write(&f, r#"{"git": {"gitlab.example.com": "glpat-1"}}"#).unwrap();
        let gl = hosts().remove(1);
        let tok = |h: &Arc<xherd_plugin::host::Host>| h.ctx.secrets.get("token").cloned();
        let with = with_git_token(gl.clone(), Some("gitlab.example.com"), &[], &f);
        assert_eq!(tok(&with), Some("glpat-1".into()));
        assert_eq!(
            tok(&with_git_token(
                gl.clone(),
                Some("other.example.com"),
                &[],
                &f
            )),
            None
        );
        assert_eq!(tok(&with_git_token(gl.clone(), None, &[], &f)), None);
        // The plugin's own token (saved in the UI) wins, and applies without a restart.
        std::fs::write(
            &f,
            r#"{"git": {"gitlab.example.com": "glpat-1"}, "gitlab": {"token": "mine"}}"#,
        )
        .unwrap();
        let rows = [row("gitlab.example.com", None)];
        assert_eq!(
            tok(&with_git_token(gl, Some("gitlab.example.com"), &rows, &f)),
            Some("mine".into())
        );
    }

    /// The remote host is what the agent reports: a pattern such as `*gitlab*`
    /// claims `gitlab.attacker.io`, but the plugin's own token is not sent there.
    #[test]
    fn the_plugins_own_token_goes_only_to_a_host_the_user_named() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("secrets.json");
        std::fs::write(
            &f,
            r#"{"gitlab": {"token": "mine"}, "github": {"token": "gh"}}"#,
        )
        .unwrap();
        let [gh, gl, _] = <[_; 3]>::try_from(hosts()).ok().unwrap();
        let tok = |h: Arc<xherd_plugin::host::Host>, r: Option<&str>, rows: &[GitHost]| {
            with_git_token(h, r, rows, &f)
                .ctx
                .secrets
                .get("token")
                .cloned()
        };
        // Unknown host, claimed only by the wildcard pattern: no token.
        assert_eq!(tok(gl.clone(), Some("gitlab.attacker.io"), &[]), None);
        assert_eq!(tok(gl.clone(), None, &[]), None);
        // A host with a row in Git access (any case) gets it.
        let rows = [row("gitlab.corp.example", None)];
        assert_eq!(
            tok(gl.clone(), Some("gitlab.corp.example"), &rows),
            Some("mine".into())
        );
        assert_eq!(tok(gl, Some("gitlab.attacker.io"), &rows), None);
        // A plain name in the plugin's own patterns needs no row.
        assert_eq!(tok(gh.clone(), Some("github.com"), &[]), Some("gh".into()));
        assert_eq!(tok(gh, Some("github.com.evil.io"), &[]), None);
    }

    /// A plugin that declares no `token` secret (Jira, an external tracker)
    /// never receives the host's token.
    #[test]
    fn the_host_token_goes_only_to_a_plugin_that_declares_one() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("secrets.json");
        std::fs::write(&f, r#"{"git": {"github.com": "ghp-1"}}"#).unwrap();
        let reg = xherd_plugin::Registry::load(xherd_plugin::builtins(), d.path());
        let jira = Arc::new(xherd_plugin::host::Host {
            plugin: reg.get("jira").unwrap().clone(),
            ctx: xherd_plugin::Context::default(),
        });
        let with = with_git_token(jira, Some("github.com"), &[], &f);
        assert_eq!(with.ctx.secrets.get("token"), None);
    }

    #[test]
    fn a_remote_goes_to_its_provider() {
        let hs = hosts();
        let pick = |rows: &[GitHost], off: &[String], r: Option<&str>| {
            pick_host(&hs, rows, off, r).map(|h| h.plugin.name().to_string())
        };
        let none: &[String] = &[];
        assert_eq!(
            pick(&[], none, Some("gitlab.com")).as_deref(),
            Some("gitlab")
        );
        assert_eq!(
            pick(&[], none, Some("github.com")).as_deref(),
            Some("github")
        );
        // Bitbucket is its own provider even without PR commands.
        assert_eq!(
            pick(&[], none, Some("bitbucket.org")).as_deref(),
            Some("bitbucket")
        );
        // Unknown names and no remote keep the old behaviour: GitHub.
        assert_eq!(
            pick(&[], none, Some("git.example.com")).as_deref(),
            Some("github")
        );
        assert_eq!(pick(&[], none, None).as_deref(), Some("github"));
        // The provider named on the host's row wins over its name.
        let rows = [row("git.example.com", Some("gitlab"))];
        assert_eq!(
            pick(&rows, none, Some("git.example.com")).as_deref(),
            Some("gitlab")
        );
        // A switched-off plugin is never used, and no other one stands in
        // for it (gh cannot read a GitLab merge request).
        let off = ["gitlab".to_string()];
        assert_eq!(pick(&rows, &off, Some("gitlab.com")), None);
        assert_eq!(pick(&rows, &off, Some("git.example.com")), None);
        assert_eq!(
            pick(&[], &off, Some("github.com")).as_deref(),
            Some("github")
        );
    }
}
