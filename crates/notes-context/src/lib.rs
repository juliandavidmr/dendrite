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
pub use engine::{FetchResult, fetch_github, fetch_issues, fetch_pull_requests, fetch_releases};
pub use entity::{
    BlockText, EntityKind, EntityRef, IssueRef, PrRef, ReleaseRef, infer_default_repo, recognize,
};
pub use exec::{CmdOutput, Exec, SystemExec};
pub use github::{CheckState, IssueFacts, PrFacts, PrPhase, PrState, ReleaseFacts};
pub use manifest::{
    PURPOSE_ISSUE_GH, PURPOSE_ISSUE_REST, PURPOSE_PR_GH, PURPOSE_PR_REST, PURPOSE_RELEASE_GH,
    PURPOSE_RELEASE_REST, ProviderManifest, Tier, builtin_providers, merge_overrides,
};
pub use notify::{Notification, NotificationCenter, NotificationKind, ToolNeed};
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

/// How long ago something happened, rounded for display. Apps turn it into text in their
/// own language; [`format_age`] is the English form.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Age {
    JustNow,
    Minutes(i64),
    Hours(i64),
    Days(i64),
}

impl Age {
    pub fn between(then_ms: i64, now_ms: i64) -> Self {
        let secs = (now_ms - then_ms).max(0) / 1000;
        match secs {
            0..=44 => Self::JustNow,
            45..=3599 => Self::Minutes((secs / 60).max(1)),
            3600..=86_399 => Self::Hours(secs / 3600),
            _ => Self::Days(secs / 86_400),
        }
    }
}

/// Short English age such as "just now", "3 min ago", "2 h ago".
pub fn format_age(then_ms: i64, now_ms: i64) -> String {
    match Age::between(then_ms, now_ms) {
        Age::JustNow => "just now".into(),
        Age::Minutes(n) => format!("{n} min ago"),
        Age::Hours(n) => format!("{n} h ago"),
        Age::Days(n) => format!("{n} d ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_round_to_the_largest_unit() {
        assert_eq!(Age::between(0, 10_000), Age::JustNow);
        assert_eq!(Age::between(0, 45_000), Age::Minutes(1));
        assert_eq!(Age::between(0, 7_200_000), Age::Hours(2));
        assert_eq!(Age::between(0, 3 * 86_400_000), Age::Days(3));
        assert_eq!(Age::between(10, 0), Age::JustNow);
        assert_eq!(format_age(0, 180_000), "3 min ago");
    }
}
