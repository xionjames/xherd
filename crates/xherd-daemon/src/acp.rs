//! The ACP driver (R6–R8): xherd is the ACP client of an agent started as a
//! child process (`opencode acp`). It does not touch the actor's state
//! machine: it turns ACP into the inputs the actor already takes from a
//! runtime's hooks (`session-start`, `user-prompt-submit`, `post-tool-use`,
//! `stop` reports, a permission request) and sends each `session/update` to
//! the job's chat.
//!
//! Host only: the child runs as the daemon's user (design, "Running as the
//! agents' user").

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;
use xherd_core::chat::PermOption;
use xherd_core::exec::ENV_ALLOWLIST;
use xherd_core::report::{Report, ReportEvent};

use crate::actor::{AcpEvent, PermRequest};
use crate::driver::{Driver, DriverError, JobCtx, Result};
use crate::supervisor::SupervisorHandle;
use xherd_term::PaneStatus;

/// ACP protocol version spoken (the public spec's version 1).
const PROTOCOL_VERSION: u64 = 1;

/// What the driver tells the daemon; the supervisor is the real one.
#[async_trait]
pub trait AcpHost: Send + Sync + 'static {
    async fn report(&self, r: Report);
    async fn permission(&self, job_id: &str, req: PermRequest) -> Option<PermOption>;
    fn update(&self, job_id: &str, ev: AcpEvent);
}

#[async_trait]
impl AcpHost for crate::supervisor::SupervisorHandle {
    async fn report(&self, r: Report) {
        let _ = SupervisorHandle::report(self, r, xherd_core::report::Origin::Job).await;
    }
    async fn permission(&self, job_id: &str, req: PermRequest) -> Option<PermOption> {
        SupervisorHandle::permission(self, job_id, req).await
    }
    fn update(&self, job_id: &str, ev: AcpEvent) {
        self.acp_update(job_id, ev);
    }
}

#[derive(Default)]
pub struct AcpDriver {
    host: OnceLock<Arc<dyn AcpHost>>,
    /// Live sessions by the job's session name.
    procs: Mutex<HashMap<String, Arc<Session>>>,
}

struct Session {
    job_id: String,
    pid: Option<u32>,
    stdin: tokio::sync::Mutex<ChildStdin>,
    next_id: AtomicU64,
    seq: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<std::result::Result<Value, Value>>>>,
    /// The ACP session id, once `session/new` or `session/load` answered.
    session_id: OnceLock<String>,
    /// `session/load` replays history as updates: they are dropped.
    loading: AtomicBool,
    /// Set by `stop`: a prompt that ends later belongs to a dead session.
    ended: AtomicBool,
    /// The agent's text in the running turn, sent with its `stop` report.
    turn: Mutex<TurnText>,
}

/// The last message of a turn: text after a tool call replaces what came
/// before it.
#[derive(Default)]
struct TurnText {
    text: String,
    after_tool: bool,
}

impl TurnText {
    fn add(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("tool_call") => self.after_tool = true,
            Some("agent_message_chunk") => {
                if let Some(t) = update["content"]["text"].as_str() {
                    if std::mem::take(&mut self.after_tool) {
                        self.text.clear();
                    }
                    self.text.push_str(t);
                }
            }
            _ => {}
        }
    }
}

impl AcpDriver {
    /// Called once by `Daemon::start`, when the supervisor exists.
    pub fn bind(&self, host: Arc<dyn AcpHost>) {
        let _ = self.host.set(host);
    }

    fn host(&self) -> Result<Arc<dyn AcpHost>> {
        self.host
            .get()
            .cloned()
            .ok_or_else(|| DriverError("the acp driver is not bound to a daemon".into()))
    }

    fn session(&self, a: &JobCtx) -> Result<Arc<Session>> {
        self.procs
            .lock()
            .unwrap()
            .get(&a.name)
            .cloned()
            .ok_or_else(|| DriverError(format!("no acp session for {}", a.name)))
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

impl Session {
    async fn write(&self, line: String) -> std::io::Result<()> {
        let mut w = self.stdin.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.write_all(b"\n").await?;
        w.flush().await
    }

    /// A request; the answer is the `result`, or the `error` object.
    async fn call(&self, method: &str, params: Value) -> std::result::Result<Value, Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        // `id` first, so the line has a fixed shape for simple fakes.
        let line = format!(
            r#"{{"id":{id},"jsonrpc":"2.0","method":{},"params":{params}}}"#,
            json!(method)
        );
        if let Err(e) = self.write(line).await {
            self.pending.lock().unwrap().remove(&id);
            return Err(json!({"message": e.to_string()}));
        }
        match rx.await {
            Ok(r) => r,
            Err(_) => Err(json!({"message": "the agent exited"})),
        }
    }

    async fn notify(&self, method: &str, params: Value) {
        let line = format!(
            r#"{{"jsonrpc":"2.0","method":{},"params":{params}}}"#,
            json!(method)
        );
        let _ = self.write(line).await;
    }

    async fn respond(&self, id: &Value, result: std::result::Result<Value, Value>) {
        let body = match result {
            Ok(v) => format!(r#""result":{v}"#),
            Err(e) => format!(r#""error":{e}"#),
        };
        let _ = self
            .write(format!(r#"{{"id":{id},"jsonrpc":"2.0",{body}}}"#))
            .await;
    }

    fn report(&self, event: ReportEvent, payload: Value) -> Report {
        // `max(last + 1, now in µs)`, like the CLI's sequence numbers.
        let mut seq = 0;
        let _ = self
            .seq
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |l| {
                seq = (l + 1).max(now_us());
                Some(seq)
            });
        Report {
            id: xherd_core::new_id(),
            job_id: self.job_id.clone(),
            event,
            payload,
            seq,
            at: now_ms(),
        }
    }
}

/// `allow_once` etc. of a permission request's options, as the id to pick.
fn pick_option(options: &[Value], answer: Option<PermOption>) -> Value {
    let find = |kinds: &[&str]| {
        kinds.iter().find_map(|k| {
            options
                .iter()
                .find(|o| o["kind"] == *k)
                .and_then(|o| o["optionId"].as_str())
        })
    };
    let id = match answer {
        Some(PermOption::Allow) => find(&["allow_once", "allow_always"]),
        Some(PermOption::AllowAlways) => find(&["allow_always", "allow_once"]),
        Some(PermOption::Deny) => find(&["reject_once", "reject_always"]),
        None => None,
    };
    match id {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

/// What the agent sends: answers, its requests and its notifications.
async fn read_loop(
    drv: Arc<AcpDriver>,
    name: String,
    s: Arc<Session>,
    host: Arc<dyn AcpHost>,
    out: tokio::process::ChildStdout,
) {
    let mut lines = BufReader::new(out).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg["method"].as_str();
        match (method, msg.get("id")) {
            (None, Some(id)) => {
                // An answer to one of our requests.
                let Some(id) = id.as_u64() else { continue };
                let tx = s.pending.lock().unwrap().remove(&id);
                if let Some(tx) = tx {
                    let _ = tx.send(match msg.get("error") {
                        Some(e) => Err(e.clone()),
                        None => Ok(msg["result"].clone()),
                    });
                }
            }
            (Some("session/update"), None) => {
                if s.loading.load(Ordering::SeqCst) {
                    continue;
                }
                let update = &msg["params"]["update"];
                s.turn.lock().unwrap().add(update);
                host.update(&s.job_id, AcpEvent::Update(update.to_string()));
                if update["sessionUpdate"] == "tool_call_update" && update["status"] == "completed"
                {
                    let r = s.report(
                        ReportEvent::PostToolUse,
                        json!({"tool_name": update["toolCallId"]}),
                    );
                    let host = host.clone();
                    tokio::spawn(async move { host.report(r).await });
                }
            }
            (Some("session/request_permission"), Some(id)) => {
                let (id, params) = (id.clone(), msg["params"].clone());
                let (s, host) = (s.clone(), host.clone());
                tokio::spawn(async move {
                    let options = params["options"].as_array().cloned().unwrap_or_default();
                    let tc = &params["toolCall"];
                    let req = PermRequest {
                        tool: tc["title"]
                            .as_str()
                            .or(tc["kind"].as_str())
                            .unwrap_or("tool")
                            .to_string(),
                        input: tc.get("rawInput").cloned().unwrap_or_else(|| tc.clone()),
                        suggestions: options.iter().any(|o| o["kind"] == "allow_always"),
                        agent_id: None,
                    };
                    let answer = host.permission(&s.job_id, req).await;
                    s.respond(&id, Ok(pick_option(&options, answer))).await;
                });
            }
            (Some(_), Some(id)) => {
                // `fs/*`, `terminal/*`: no such capability is advertised.
                let id = id.clone();
                let s = s.clone();
                tokio::spawn(async move {
                    s.respond(
                        &id,
                        Err(json!({"code": -32601, "message": "method not found"})),
                    )
                    .await;
                });
            }
            _ => {}
        }
    }
    // The child is gone: answers still waited for fail.
    s.pending.lock().unwrap().clear();
    let mut procs = drv.procs.lock().unwrap();
    if procs.get(&name).is_some_and(|p| Arc::ptr_eq(p, &s)) {
        procs.remove(&name);
    }
}

/// `initialize`, then `session/load` of `resume` when offered, else
/// `session/new`; then `session-start`.
async fn handshake(s: Arc<Session>, host: Arc<dyn AcpHost>, cwd: String, resume: Option<String>) {
    let init = s
        .call(
            "initialize",
            json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": {}}),
        )
        .await;
    let Ok(init) = init else {
        tracing::warn!(job = %s.job_id, "acp initialize failed");
        return;
    };
    let can_load = init["agentCapabilities"]["loadSession"] == true;
    let mut id = None;
    if let (true, Some(old)) = (can_load, resume) {
        s.loading.store(true, Ordering::SeqCst);
        let r = s
            .call(
                "session/load",
                json!({"sessionId": old, "cwd": cwd, "mcpServers": []}),
            )
            .await;
        s.loading.store(false, Ordering::SeqCst);
        if r.is_ok() {
            id = Some(old);
        }
    }
    if id.is_none() {
        match s
            .call("session/new", json!({"cwd": cwd, "mcpServers": []}))
            .await
        {
            Ok(r) => id = r["sessionId"].as_str().map(str::to_string),
            Err(e) => tracing::warn!(job = %s.job_id, error = %e, "acp session/new failed"),
        }
    }
    let Some(id) = id else { return };
    let _ = s.session_id.set(id.clone());
    host.report(s.report(ReportEvent::SessionStart, json!({"session_id": id})))
        .await;
}

#[async_trait]
impl Driver for Arc<AcpDriver> {
    async fn start(&self, a: &JobCtx, argv: &[String]) -> Result<()> {
        let host = self.host()?;
        if self.procs.lock().unwrap().contains_key(&a.name) {
            return Err(DriverError(format!(
                "an acp session named {} already exists",
                a.name
            )));
        }
        let program = argv
            .first()
            .ok_or_else(|| DriverError("no acp command".into()))?;
        let mut c = Command::new(program);
        c.args(&argv[1..])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .current_dir(&a.workdir);
        #[cfg(unix)]
        c.process_group(0);
        for k in ENV_ALLOWLIST {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        for (k, v) in &a.env {
            c.env(k, v);
        }
        let mut child: Child = c
            .spawn()
            .map_err(|e| DriverError(format!("cannot start {program}: {e}")))?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("stdin piped");
        let stdout = child.stdout.take().expect("stdout piped");
        let s = Arc::new(Session {
            job_id: a.id.clone(),
            pid,
            stdin: tokio::sync::Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            seq: AtomicU64::new(now_us()),
            pending: Mutex::default(),
            session_id: OnceLock::new(),
            loading: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            turn: Mutex::default(),
        });
        self.procs.lock().unwrap().insert(a.name.clone(), s.clone());
        // Reap the child when it ends; the read loop sees its output close.
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        tokio::spawn(read_loop(
            self.clone(),
            a.name.clone(),
            s.clone(),
            host.clone(),
            stdout,
        ));
        let cwd = a.workdir.to_string_lossy().to_string();
        tokio::spawn(handshake(s, host, cwd, a.resume.clone()));
        Ok(())
    }

    /// There is no window to respawn: the ACP process is the agent.
    async fn respawn(&self, a: &JobCtx, argv: &[String]) -> Result<()> {
        self.stop(a).await?;
        self.start(a, argv).await
    }

    /// A prompt: the `user-prompt-submit` report, `session/prompt`, and at its
    /// end the `stop` report. Returns at once; the turn runs in a task.
    async fn send(&self, a: &JobCtx, text: &str, _enters: u32) -> Result<()> {
        let host = self.host()?;
        let s = self.session(a)?;
        let Some(sid) = s.session_id.get().cloned() else {
            return Err(DriverError("the acp session is not ready".into()));
        };
        let text = text.to_string();
        tokio::spawn(async move {
            host.report(s.report(ReportEvent::UserPromptSubmit, json!({})))
                .await;
            *s.turn.lock().unwrap() = TurnText::default();
            let r = s
                .call(
                    "session/prompt",
                    json!({"sessionId": sid, "prompt": [{"type": "text", "text": text}]}),
                )
                .await;
            // Stopped meanwhile (a pause, a kill): the end is not the job's.
            if s.ended.load(Ordering::SeqCst) {
                return;
            }
            host.update(&s.job_id, AcpEvent::PromptEnd);
            let payload = match &r {
                // The text lets the stop see a question (R-518).
                Ok(v) => json!({
                    "stop_reason": v["stopReason"],
                    "message": std::mem::take(&mut s.turn.lock().unwrap().text),
                }),
                // A failed turn said nothing: earlier choices must go.
                Err(e) => json!({"error": e, "message": ""}),
            };
            host.report(s.report(ReportEvent::Stop, payload)).await;
        });
        Ok(())
    }

    async fn interrupt(&self, a: &JobCtx) -> Result<()> {
        let s = self.session(a)?;
        if let Some(sid) = s.session_id.get() {
            s.notify("session/cancel", json!({"sessionId": sid})).await;
        }
        Ok(())
    }

    async fn send_keys(&self, _a: &JobCtx, _keys: &[String]) -> Result<()> {
        Err(DriverError(
            "an acp job has no screen to press keys in".into(),
        ))
    }

    /// Kill the process group. Not an error when it is already gone.
    async fn stop(&self, a: &JobCtx) -> Result<()> {
        let s = self.procs.lock().unwrap().remove(&a.name);
        if let Some(s) = &s {
            s.ended.store(true, Ordering::SeqCst);
        }
        if let Some(pid) = s.and_then(|s| s.pid) {
            let _ = xherd_core::exec::run(xherd_core::exec::Cmd::new([
                "kill".to_string(),
                "-KILL".into(),
                "--".into(),
                format!("-{pid}"),
            ]))
            .await;
        }
        Ok(())
    }

    async fn sessions(&self) -> Result<Vec<String>> {
        Ok(self.procs.lock().unwrap().keys().cloned().collect())
    }

    /// No screen.
    async fn capture(&self, _a: &JobCtx, _lines: u32) -> Result<String> {
        Ok(String::new())
    }

    async fn start_action(&self, _: &JobCtx, _: &str, _: &[String], _: u32) -> Result<()> {
        Err(DriverError("actions run on the terminal driver".into()))
    }
    async fn action_status(&self, _: &str) -> Result<Option<PaneStatus>> {
        Ok(None)
    }
    async fn action_history(&self, _: &str, _: usize) -> Result<String> {
        Ok(String::new())
    }
    async fn interrupt_session(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn stop_session(&self, _: &str) -> Result<()> {
        Ok(())
    }
}
