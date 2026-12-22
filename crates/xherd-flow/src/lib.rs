//! Flow packs (design §6): the `xherd-flow.yaml` manifest, its stage graph and
//! `next` rules, command templates, and document frontmatter. The daemon never
//! interprets a pack's prose; it only needs what is here.

pub mod approve;
pub mod frontmatter;
pub mod install;
pub mod manifest;
pub mod memory;
pub mod pr_doc;
pub mod pr_review;
pub mod progress;
pub mod questions;
pub mod review;
pub mod tasks;
pub mod template;
pub mod xap;

pub use manifest::{
    Condition, Facts, Flow, GateKind, GateSpec, MemoryNote, NextRule, Pack, PackError, StageDef,
};

/// XAP major version this daemon speaks (xap.md §9).
pub const XAP_PROTOCOL: u32 = 1;

/// Name of the built-in pack.
pub const BUILTIN: &str = "xherd";

/// The built-in xherd pack (spec §7), with xherd's own version.
pub fn builtin() -> Pack {
    Pack {
        version: xherd_core::VERSION.to_string(),
        ..Pack::parse(include_str!("../../../packs/xherd/xherd-flow.yaml"))
            .expect("built-in xherd manifest is valid (tested)")
    }
}
