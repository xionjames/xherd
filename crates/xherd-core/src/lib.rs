//! xherd domain: agent statuses and lifecycle, status reports, flow types,
//! paths and config, and the external command runner.

pub mod action;
pub mod action_detect;
pub mod agent_def;
pub mod autonomy;
pub mod changes;
pub mod chat;
pub mod choices;
pub mod config;
pub mod container;
pub mod domain;
pub mod exec;
pub mod git_auth;
pub mod gitconfig;
pub mod guard;
pub mod hash;
pub mod job;
pub mod limit;
pub mod mcp;
pub mod model;
pub mod new;
pub mod paths;
pub mod permission;
pub mod pr;
pub mod profile;
pub mod queue;
pub mod report;
pub mod resolve;
pub mod runner;
pub mod status;
pub mod ticket;
pub mod todo;
pub mod tripwire;
pub mod untrusted;
pub mod upload;
pub mod usage;
pub mod xap;

pub use job::{Job, Millis, Ticket, new_id, now_ms};
pub use status::{Status, Trigger};

/// The Cargo version: what compatibility checks and the store compare.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The version shown to people (see `build.rs`): the git tag of a release,
/// `<tag>+<commits>.<hash>` in development, `dev` for a build with neither
/// git nor `XHERD_VERSION`.
pub const BUILD_VERSION: &str = env!("XHERD_BUILD_VERSION");

/// The build script's version rules, compiled here only to test them.
#[cfg(test)]
#[path = "../version.rs"]
mod build_version;
