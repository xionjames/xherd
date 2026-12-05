//! Clock, change hub and tokens.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use xherd_core::{Job, Millis};
use xherd_store::Store;

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Millis;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Millis {
        xherd_core::now_ms()
    }
}

/// Test clock moved by hand.
#[derive(Default)]
pub struct ManualClock(AtomicI64);

impl ManualClock {
    pub fn new(at: Millis) -> ManualClock {
        ManualClock(AtomicI64::new(at))
    }
    pub fn advance(&self, ms: Millis) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Millis {
        self.0.load(Ordering::SeqCst)
    }
}

/// Published on every agent change; the websocket hub (M2) forwards these.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Change {
    Job {
        job: Box<Job>,
    },
    /// A job was deleted (S1); clients drop it.
    JobDeleted {
        job_id: String,
    },
    /// `kind` (`gate`, `blocked`, `idle`…) tells which notification a new one
    /// replaces: one per agent and kind (spec §16.3).
    Notify {
        job_id: String,
        kind: String,
        text: String,
    },
    /// A saved agent was created, changed, archived or deleted; the UI refetches `/agents`.
    Agents,
    /// An automatic runtime install started or ended; the UI reloads `/checks`.
    Checks,
}

pub type Hub = broadcast::Sender<Change>;

pub fn hub() -> Hub {
    broadcast::channel(1024).0
}

pub const TOKEN_USER: &str = "user";
/// Tokens of a job's session. Kind `agent` is what sessions started before
/// #141 hold; it is still accepted but never minted.
pub const TOKEN_JOB: &str = "job";
pub const TOKEN_AGENT: &str = "agent";
/// A browser's signed-in session on a trusted host (#230); the subject is the host.
pub const TOKEN_SESSION: &str = "session";
pub const SESSION_DAYS: i64 = 30;
/// A paired phone (#230, part 2): steering rights only; the subject is the
/// host and the label the device's name.
pub const TOKEN_DEVICE: &str = "device";
pub const SCOPE_STEER: &str = "steer";
/// A device unused for this long is refused and revoked (R9b).
pub const DEVICE_IDLE_DAYS: i64 = 90;
/// How long a pairing code lasts (R1).
pub const PAIR_CODE_MS: Millis = 600_000;
pub const SCOPE_HOOKS: &str = "hooks";
pub const SCOPE_XAP: &str = "xap";
/// `xherd credential` from the agent's session (R-684).
pub const SCOPE_CREDENTIAL: &str = "credential";

/// A new random token (`xh_` + 64 hex chars).
pub fn generate_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS randomness");
    format!("xh_{}", hex::encode(b))
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Create and store (hashed) a token; returns the clear value, shown once.
pub async fn mint_token(
    store: &Store,
    kind: &str,
    subject: Option<&str>,
    scopes: &[&str],
    now: Millis,
) -> xherd_store::Result<String> {
    let token = generate_token();
    store
        .insert_token(
            &xherd_core::new_id(),
            kind,
            subject,
            None,
            scopes,
            &hash_token(&token),
            now,
        )
        .await?;
    Ok(token)
}

const LIMIT_FAILURES: usize = 5;
const LIMIT_WINDOW_MS: Millis = 60_000;

/// Failed credentials on proxied requests, in memory (#230, R4): 5 failures
/// within 60 s block every credentialed proxied request for 60 s. One counter
/// for all clients, since they share the proxy's address. The mutex is held
/// only for a few steps, never across an `.await`.
#[derive(Default)]
pub struct AuthLimit(Mutex<LimitState>);

#[derive(Default)]
struct LimitState {
    fails: VecDeque<Millis>,
    blocked_until: Millis,
}

impl AuthLimit {
    pub fn blocked(&self, now: Millis) -> bool {
        now < self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_until
    }

    pub fn fail(&self, now: Millis) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while s.fails.front().is_some_and(|t| now - t >= LIMIT_WINDOW_MS) {
            s.fails.pop_front();
        }
        s.fails.push_back(now);
        if s.fails.len() >= LIMIT_FAILURES {
            s.blocked_until = now + LIMIT_WINDOW_MS;
            s.fails.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_failures_in_a_minute_block_for_a_minute() {
        let l = AuthLimit::default();
        for i in 0..4 {
            l.fail(i * 1000);
            assert!(!l.blocked(i * 1000));
        }
        l.fail(4000);
        assert!(l.blocked(4001));
        assert!(l.blocked(63_999));
        assert!(!l.blocked(64_000));
        l.fail(64_000);
        assert!(!l.blocked(64_001), "the count starts again after a block");
    }

    #[test]
    fn old_failures_expire() {
        let l = AuthLimit::default();
        for i in 0..4 {
            l.fail(i);
        }
        l.fail(60_000);
        assert!(!l.blocked(60_001));
    }
}
