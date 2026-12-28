//! Setting up a new worktree before its agent starts (issue #340): one step
//! is the profile's copy or one of its commands. The job's actor drives the
//! steps; this runs them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use xherd_core::Job;
use xherd_core::config::Secrets;
use xherd_core::exec::{self, Cmd};

use crate::actor::ActionError;

/// Longest a step may run (R8).
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Bytes of a failed command's output that are kept, from its end.
const OUTPUT_TAIL: usize = 16 * 1024;
/// Cap of the `copy-files` answer, which lists every copied file.
const COPY_ANSWER_MAX: usize = 64 * 1024 * 1024;

pub(crate) enum Step {
    Copy(Vec<String>),
    Command(String),
}

impl Step {
    /// What the job shows as the current step.
    pub(crate) fn name(&self) -> &str {
        match self {
            Step::Copy(_) => "copy",
            Step::Command(c) => c,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Short, for events and notices: never holds output.
    pub why: String,
    /// What the job page shows.
    pub output: String,
}

fn failure(why: &str, output: impl Into<String>) -> Failure {
    Failure {
        why: why.into(),
        output: output.into(),
    }
}

/// The daemon writes the hook files again during setup, as a copy or a command
/// may replace a runtime's settings file: it holds the plugins and packs.
pub struct HookFilesReq {
    pub job: Job,
    pub reply: oneshot::Sender<Result<(), ActionError>>,
}

/// Copy the profile's entries (R2), in process or through `xherd copy-files`
/// as the agents' user. Returns the warnings.
pub(crate) async fn copy(
    xherd_bin: String,
    entries: Vec<String>,
    job: Job,
) -> Result<Vec<String>, Failure> {
    let (Some(source), Some(worktree)) = (job.repo.clone(), job.workdir.clone()) else {
        return Err(failure("no worktree", "the job has no worktree"));
    };
    let (source, worktree) = (PathBuf::from(source), PathBuf::from(worktree));
    if xherd_core::runner::runner_socket().is_some() {
        return copy_as_agent(&xherd_bin, &source, &worktree, &entries).await;
    }
    xherd_git::Git::new("git")
        .copy_untracked(&source, &worktree, &entries)
        .await
        .map(|c| c.warnings)
        .map_err(|e| failure("copy refused", e.to_string()))
}

/// Run a step, then write the hook files when it failed or `due` (it copied,
/// or it is the last). The step's own failure is the one reported.
pub(crate) async fn with_hooks(
    step: impl Future<Output = Result<Vec<String>, Failure>>,
    due: bool,
    job: Job,
    hooks: mpsc::UnboundedSender<HookFilesReq>,
) -> Result<Vec<String>, Failure> {
    let result = step.await;
    if !due && result.is_ok() {
        return result;
    }
    let written = write_hooks(job, hooks).await;
    let warnings = result?;
    written?;
    Ok(warnings)
}

async fn write_hooks(job: Job, hooks: mpsc::UnboundedSender<HookFilesReq>) -> Result<(), Failure> {
    let (reply, done) = oneshot::channel();
    let gone = || failure("hook files", "the daemon is stopping");
    hooks
        .send(HookFilesReq { job, reply })
        .map_err(|_| gone())?;
    done.await
        .map_err(|_| gone())?
        .map_err(|e| failure("hook files", e.message))
}

async fn copy_as_agent(
    xherd_bin: &str,
    source: &Path,
    worktree: &Path,
    entries: &[String],
) -> Result<Vec<String>, Failure> {
    let request =
        serde_json::json!({"source": source, "worktree": worktree, "entries": entries}).to_string();
    let mut cmd = Cmd::new([xherd_bin, "copy-files"])
        .timeout(TIMEOUT)
        .as_agent();
    cmd.stdin = Some(request.into_bytes());
    cmd.max_output = COPY_ANSWER_MAX;
    let out = exec::run(cmd)
        .await
        .map_err(|e| failure("did not run", e.to_string()))?;
    if !out.success() {
        return Err(failure("copy refused", out.stderr));
    }
    serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .ok()
        .and_then(|v| serde_json::from_value(v["warnings"].clone()).ok())
        .ok_or_else(|| failure("bad answer", "xherd copy-files gave no readable answer"))
}

/// Run one setup command (R6): `argv` is `sh -c` with stderr joined to stdout,
/// behind the job's toolchain. The output is kept only when it fails, redacted.
pub(crate) async fn command(
    argv: Vec<String>,
    env: Vec<(String, String)>,
    worktree: PathBuf,
    secrets: PathBuf,
) -> Result<Vec<String>, Failure> {
    let mut cmd = Cmd::new(argv).cwd(worktree).timeout(TIMEOUT).as_agent();
    cmd.env = env;
    let out = exec::run(cmd)
        .await
        .map_err(|e| failure("did not run", e.to_string()))?;
    if out.success() {
        return Ok(Vec::new());
    }
    let why = match out.code {
        _ if out.timed_out => "timed out".to_string(),
        Some(c) => format!("exit {c}"),
        None => "killed".to_string(),
    };
    let values = Secrets::load(&secrets)
        .map(|s| s.values())
        .map_err(|e| failure(&why, format!("output withheld: secrets.json: {e}")))?;
    // Redact first: a cut could leave half a secret that no longer matches.
    let all = exec::redact(&format!("{}{}", out.stdout_str(), out.stderr), &values);
    Err(failure(&why, tail(&all)))
}

fn tail(text: &str) -> &str {
    let mut start = text.len().saturating_sub(OUTPUT_TAIL);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
