//! Declarative provider manifests. Built-ins cover GitHub pull requests; users can override
//! fields (purpose, ttl, install hints) or disable a provider through a JSON setting.

use serde::{Deserialize, Serialize};

use crate::tools::ToolId;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Local, read-only: may run automatically.
    #[default]
    Read,
    /// Network GET to allow-listed hosts: may run automatically.
    Network,
    /// Changes something: only after an explicit confirmation showing the exact command.
    Write,
}

impl Tier {
    pub fn runs_automatically(self) -> bool {
        !matches!(self, Self::Write)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Requires {
    pub bin: String,
    #[serde(default)]
    pub min_version: Option<String>,
    /// Exit status 0 means authenticated.
    #[serde(default)]
    pub auth_check: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Install {
    #[serde(default)]
    pub brew: Option<String>,
    #[serde(default)]
    pub docs: Option<String>,
    /// Interactive login command, opened in a terminal rather than run in-app.
    #[serde(default)]
    pub login: Option<Vec<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProviderManifest {
    pub id: String,
    pub tool: ToolId,
    /// One line shown in the tools hover card: what this provider is used for.
    pub purpose: String,
    /// Entity tag this provider resolves, e.g. `github_pr`.
    pub matches: String,
    #[serde(default)]
    pub tier: Tier,
    pub ttl_secs: u64,
    #[serde(default)]
    pub requires: Requires,
    #[serde(default)]
    pub install: Install,
    /// Provider to try when this one's tool is unavailable.
    #[serde(default)]
    pub fallback: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// Hosts a `network` provider may contact.
    #[serde(default)]
    pub allow_hosts: Vec<String>,
}

fn enabled() -> bool {
    true
}

/// Built-in purpose lines (English). Apps may show a translation when a purpose equals one
/// of these; overridden purposes are user text and are shown as written.
pub const PURPOSE_PR_GH: &str = "Read pull request state, CI and stack (base → head)";
pub const PURPOSE_PR_REST: &str =
    "Read public pull request state and stack via the GitHub REST API";
pub const PURPOSE_RELEASE_GH: &str = "Read the latest release of a repository";
pub const PURPOSE_RELEASE_REST: &str = "Read the latest public release via the GitHub REST API";
pub const PURPOSE_ISSUE_GH: &str = "Read issue state, assignees and labels";
pub const PURPOSE_ISSUE_REST: &str = "Read public issue state via the GitHub REST API";

pub const GITHUB_PR_GH: &str = "github_pr";
pub const GITHUB_PR_REST: &str = "github_rest_curl";

pub fn builtin_providers() -> Vec<ProviderManifest> {
    vec![
        ProviderManifest {
            id: GITHUB_PR_GH.into(),
            tool: ToolId::Gh,
            purpose: PURPOSE_PR_GH.into(),
            matches: "github_pr".into(),
            tier: Tier::Read,
            ttl_secs: 300,
            requires: Requires {
                bin: "gh".into(),
                min_version: Some("2.20.0".into()),
                auth_check: Some(vec!["auth".into(), "status".into()]),
            },
            install: Install {
                brew: Some("gh".into()),
                docs: Some("https://cli.github.com".into()),
                login: Some(vec!["gh".into(), "auth".into(), "login".into()]),
            },
            fallback: Some(GITHUB_PR_REST.into()),
            enabled: true,
            allow_hosts: vec!["api.github.com".into()],
        },
        ProviderManifest {
            id: GITHUB_PR_REST.into(),
            tool: ToolId::Curl,
            purpose: PURPOSE_PR_REST.into(),
            matches: "github_pr".into(),
            tier: Tier::Network,
            ttl_secs: 600,
            requires: Requires {
                bin: "curl".into(),
                min_version: None,
                auth_check: None,
            },
            install: Install {
                brew: Some("curl".into()),
                docs: Some("https://curl.se".into()),
                login: None,
            },
            fallback: None,
            enabled: true,
            allow_hosts: vec!["api.github.com".into()],
        },
    ]
}

/// Applies user overrides (matched by `id`) on top of `base`; unknown ids are appended.
/// Invalid JSON leaves `base` untouched and returns the parse error for display.
pub fn merge_overrides(
    mut base: Vec<ProviderManifest>,
    overrides_json: &str,
) -> Result<Vec<ProviderManifest>, serde_json::Error> {
    let overrides: Vec<serde_json::Value> = serde_json::from_str(overrides_json)?;
    for value in overrides {
        let Some(id) = value.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if let Some(existing) = base.iter_mut().find(|m| m.id == id) {
            let mut merged = serde_json::to_value(&*existing)?;
            if let (Some(target), Some(patch)) = (merged.as_object_mut(), value.as_object()) {
                for (k, v) in patch {
                    target.insert(k.clone(), v.clone());
                }
            }
            *existing = serde_json::from_value(merged)?;
        } else {
            base.push(serde_json::from_value(value)?);
        }
    }
    Ok(base)
}

pub fn find<'a>(manifests: &'a [ProviderManifest], id: &str) -> Option<&'a ProviderManifest> {
    manifests.iter().find(|m| m.id == id && m.enabled)
}

/// Enabled providers able to resolve `entity_tag`, primary first then fallbacks.
pub fn chain_for<'a>(
    manifests: &'a [ProviderManifest],
    entity_tag: &str,
) -> Vec<&'a ProviderManifest> {
    let fallback_ids: Vec<&str> = manifests
        .iter()
        .filter_map(|m| m.fallback.as_deref())
        .collect();
    let mut chain = Vec::new();
    let mut next = manifests
        .iter()
        .find(|m| m.enabled && m.matches == entity_tag && !fallback_ids.contains(&m.id.as_str()));
    while let Some(manifest) = next {
        if chain
            .iter()
            .any(|m: &&ProviderManifest| m.id == manifest.id)
        {
            break;
        }
        chain.push(manifest);
        next = manifest
            .fallback
            .as_deref()
            .and_then(|id| find(manifests, id));
    }
    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_chain_gh_then_curl() {
        let manifests = builtin_providers();
        let chain: Vec<_> = chain_for(&manifests, "github_pr")
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(chain, [GITHUB_PR_GH, GITHUB_PR_REST]);
    }

    #[test]
    fn overrides_patch_fields_and_can_disable() {
        let merged = merge_overrides(
            builtin_providers(),
            r#"[{"id":"github_pr","ttl_secs":60},{"id":"github_rest_curl","enabled":false}]"#,
        )
        .unwrap();
        assert_eq!(find(&merged, GITHUB_PR_GH).unwrap().ttl_secs, 60);
        assert!(find(&merged, GITHUB_PR_REST).is_none());
        let chain: Vec<_> = chain_for(&merged, "github_pr")
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(chain, [GITHUB_PR_GH]);
        assert!(merge_overrides(builtin_providers(), "not json").is_err());
    }
}
