//! Context engine: recognizes what note content refers to (entities), what the author
//! claims about it (claims), and what local tools report about it (facts).
//!
//! The rule of thumb is: the model interprets, tools verify, deterministic code mutates.
//! Nothing in this crate lets fetched content choose a command: providers are declared in
//! manifests, run with argv arrays (never shell strings), and their output is data only.

pub mod claims;
pub mod engine;
pub mod entity;
pub mod exec;
pub mod github;
pub mod manifest;
pub mod notify;
pub mod redact;
pub mod sidecar;
pub mod stack;
pub mod tools;
pub mod usage;

pub use claims::{Claim, ClaimPredicate, ListItem, detect_claims};
pub use engine::{FetchResult, fetch_github, fetch_pull_requests, fetch_releases};
pub use entity::{
    BlockText, EntityKind, EntityRef, PrRef, ReleaseRef, infer_default_repo, recognize,
};
pub use exec::{CmdOutput, Exec, SystemExec};
pub use github::{CheckState, PrFacts, PrState, ReleaseFacts};
pub use manifest::{ProviderManifest, Tier, builtin_providers, merge_overrides};
pub use notify::{Notification, NotificationCenter, NotificationKind};
pub use stack::{StackCheck, StackDirection, StackInfo, check_stack_order, compute_stacks};
pub use tools::{ToolId, ToolInfo, ToolStatus, Version, detect_tools};
pub use usage::{Purpose, ToolRun, ToolUsage, aggregate_usage};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Short human age such as "just now", "3 min ago", "2 h ago".
pub fn format_age(then_ms: i64, now_ms: i64) -> String {
    let secs = (now_ms - then_ms).max(0) / 1000;
    match secs {
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (secs / 60).max(1)),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}
