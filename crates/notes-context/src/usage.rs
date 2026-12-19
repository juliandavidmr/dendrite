//! Which tools fed a note, and for what — the data behind the top-bar tool badges.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::tools::ToolId;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolRun {
    pub tool: ToolId,
    pub provider_id: String,
    pub purpose: String,
    /// Exact command for transparency (long arguments elided).
    pub command: String,
    pub entity_keys: Vec<String>,
    pub at_ms: i64,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Purpose {
    pub provider_id: String,
    pub text: String,
    pub command: String,
    pub entity_keys: Vec<String>,
    pub last_run_ms: i64,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolUsage {
    pub tool: ToolId,
    pub purposes: Vec<Purpose>,
    pub last_run_ms: i64,
    /// Latest run of any purpose failed.
    pub failing: bool,
}

/// Groups runs by tool, then purpose (provider); the latest run of each purpose wins and
/// entity keys accumulate. Tools sort by most recent use.
pub fn aggregate_usage(runs: &[ToolRun]) -> Vec<ToolUsage> {
    let mut by_tool: BTreeMap<ToolId, BTreeMap<String, Purpose>> = BTreeMap::new();
    for run in runs {
        let purposes = by_tool.entry(run.tool).or_default();
        let purpose = purposes
            .entry(run.provider_id.clone())
            .or_insert_with(|| Purpose {
                provider_id: run.provider_id.clone(),
                text: run.purpose.clone(),
                command: run.command.clone(),
                entity_keys: Vec::new(),
                last_run_ms: i64::MIN,
                ok: run.ok,
                error: None,
            });
        for key in &run.entity_keys {
            if !purpose.entity_keys.contains(key) {
                purpose.entity_keys.push(key.clone());
            }
        }
        if run.at_ms >= purpose.last_run_ms {
            purpose.last_run_ms = run.at_ms;
            purpose.command = run.command.clone();
            purpose.ok = run.ok;
            purpose.error = run.error.clone();
        }
    }
    let mut usage: Vec<ToolUsage> = by_tool
        .into_iter()
        .map(|(tool, purposes)| {
            let purposes: Vec<Purpose> = purposes.into_values().collect();
            let latest = purposes.iter().max_by_key(|p| p.last_run_ms);
            ToolUsage {
                tool,
                last_run_ms: latest.map_or(0, |p| p.last_run_ms),
                failing: latest.is_some_and(|p| !p.ok),
                purposes,
            }
        })
        .collect();
    usage.sort_by_key(|u| std::cmp::Reverse(u.last_run_ms));
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(tool: ToolId, provider: &str, keys: &[&str], at: i64, ok: bool) -> ToolRun {
        ToolRun {
            tool,
            provider_id: provider.into(),
            purpose: format!("{provider} purpose"),
            command: format!("{tool} cmd {at}"),
            entity_keys: keys.iter().map(|k| k.to_string()).collect(),
            at_ms: at,
            ok,
            error: (!ok).then(|| "boom".into()),
        }
    }

    #[test]
    fn groups_by_tool_and_purpose_with_latest_status() {
        let usage = aggregate_usage(&[
            run(ToolId::Gh, "github_pr", &["a", "b"], 10, true),
            run(ToolId::Gh, "github_pr", &["b", "c"], 20, false),
            run(ToolId::Curl, "rest", &["d"], 5, true),
        ]);
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].tool, ToolId::Gh);
        assert!(usage[0].failing);
        let purpose = &usage[0].purposes[0];
        assert_eq!(purpose.entity_keys, ["a", "b", "c"]);
        assert_eq!(purpose.command, "gh cmd 20");
        assert_eq!(usage[1].tool, ToolId::Curl);
    }
}
