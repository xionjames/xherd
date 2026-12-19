//! A runtime's usage limit (#280): what a job keeps when it moved to another
//! runtime (R4) or waits for the limit to reset (R6).

use serde::{Deserialize, Serialize};

use crate::job::Millis;

/// The job moved from `from` to `to` because `from` hit its limit (R4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitMove {
    pub from: String,
    pub to: String,
    pub at: Millis,
}

/// The job is paused until `retry_at`, when `runtime`'s limit should be over
/// (R6). `reset_from_banner` is false when the time is the configured retry
/// wait, not a reset time the runtime printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWait {
    pub runtime: String,
    pub retry_at: Millis,
    #[serde(default)]
    pub reset_from_banner: bool,
}
