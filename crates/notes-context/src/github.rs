//! GitHub pull request facts: batched GraphQL through `gh`, REST through `curl` as fallback.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entity::{PrRef, valid_repo};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Success,
    Failure,
    Pending,
    /// No checks configured, or the provider cannot see them (REST fallback).
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PrFacts {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PrState,
    pub is_draft: bool,
    pub base_ref: String,
    pub head_ref: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`, when known.
    #[serde(default)]
    pub review: Option<String>,
    #[serde(default)]
    pub checks: CheckState,
    /// `MERGEABLE`, `CONFLICTING`, `UNKNOWN`, when known.
    #[serde(default)]
    pub mergeable: Option<String>,
    /// Head branch lives in a fork. Its branch name says nothing about this repo's branches
    /// (a fork's `main` is not the base repo's `main`), so it can never be a stack parent.
    #[serde(default)]
    pub is_cross_repo: bool,
    /// Which provider produced these facts.
    pub source: String,
}

impl PrFacts {
    pub fn key(&self) -> String {
        PrRef {
            repo: self.repo.clone(),
            number: self.number,
        }
        .key()
    }
}

const PR_FIELDS: &str = "number title url state isDraft isCrossRepository baseRefName headRefName reviewDecision mergeable commits(last:1){nodes{commit{statusCheckRollup{state}}}}";

/// One GraphQL document for many PRs, grouped by repository with aliases. Repos are
/// validated before interpolation; numbers are integers.
pub fn graphql_query(prs: &[PrRef]) -> Option<String> {
    let mut by_repo: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for pr in prs {
        if valid_repo(&pr.repo) {
            by_repo.entry(pr.repo.as_str()).or_default().push(pr.number);
        }
    }
    if by_repo.is_empty() {
        return None;
    }
    let mut query = String::from("query{");
    for (r, (repo, numbers)) in by_repo.iter_mut().enumerate() {
        numbers.sort_unstable();
        numbers.dedup();
        let (owner, name) = repo.split_once('/')?;
        query.push_str(&format!(
            "r{r}:repository(owner:\"{owner}\",name:\"{name}\"){{"
        ));
        for number in numbers {
            query.push_str(&format!(
                "p{number}:pullRequest(number:{number}){{{PR_FIELDS}}}"
            ));
        }
        query.push('}');
    }
    query.push('}');
    Some(query)
}

pub fn gh_graphql_args(prs: &[PrRef]) -> Option<Vec<String>> {
    Some(vec![
        "api".into(),
        "graphql".into(),
        "-f".into(),
        format!("query={}", graphql_query(prs)?),
    ])
}

fn str_field(node: &Value, key: &str) -> Option<String> {
    node.get(key)?.as_str().map(str::to_owned)
}

/// Parses `gh api graphql` output. Missing PRs (null nodes) are skipped: partial errors
/// still return the PRs that resolved.
pub fn parse_graphql(stdout: &str, prs: &[PrRef]) -> Vec<PrFacts> {
    let Ok(root) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    let Some(data) = root.get("data") else {
        return Vec::new();
    };
    let mut repos: Vec<&str> = prs
        .iter()
        .filter(|p| valid_repo(&p.repo))
        .map(|p| p.repo.as_str())
        .collect();
    repos.sort_unstable();
    repos.dedup();
    let mut facts = Vec::new();
    for (r, repo) in repos.iter().enumerate() {
        let Some(repo_node) = data.get(format!("r{r}")).filter(|v| v.is_object()) else {
            continue;
        };
        for pr in prs.iter().filter(|p| p.repo == *repo) {
            let Some(node) = repo_node
                .get(format!("p{}", pr.number))
                .filter(|v| v.is_object())
            else {
                continue;
            };
            let state = match node.get("state").and_then(Value::as_str) {
                Some("MERGED") => PrState::Merged,
                Some("CLOSED") => PrState::Closed,
                _ => PrState::Open,
            };
            let rollup = node
                .pointer("/commits/nodes/0/commit/statusCheckRollup/state")
                .and_then(Value::as_str);
            let checks = match rollup {
                Some("SUCCESS") => CheckState::Success,
                Some("FAILURE" | "ERROR") => CheckState::Failure,
                Some("PENDING" | "EXPECTED") => CheckState::Pending,
                _ => CheckState::Unknown,
            };
            facts.push(PrFacts {
                repo: pr.repo.clone(),
                number: pr.number,
                title: str_field(node, "title").unwrap_or_default(),
                url: str_field(node, "url").unwrap_or_else(|| pr.url()),
                state,
                is_draft: node
                    .get("isDraft")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                base_ref: str_field(node, "baseRefName").unwrap_or_default(),
                head_ref: str_field(node, "headRefName").unwrap_or_default(),
                review: str_field(node, "reviewDecision"),
                checks,
                mergeable: str_field(node, "mergeable"),
                is_cross_repo: node
                    .get("isCrossRepository")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                source: crate::manifest::GITHUB_PR_GH.into(),
            });
        }
    }
    facts
}

pub fn rest_url(pr: &PrRef) -> Option<String> {
    valid_repo(&pr.repo).then(|| {
        format!(
            "https://api.github.com/repos/{}/pulls/{}",
            pr.repo, pr.number
        )
    })
}

pub fn curl_rest_args(pr: &PrRef) -> Option<Vec<String>> {
    Some(vec![
        "-sS".into(),
        "--fail-with-body".into(),
        "--max-time".into(),
        "8".into(),
        "--proto".into(),
        "=https".into(),
        "-H".into(),
        "Accept: application/vnd.github+json".into(),
        "-H".into(),
        "User-Agent: dendrite-notes".into(),
        rest_url(pr)?,
    ])
}

pub fn parse_rest(stdout: &str, pr: &PrRef) -> Option<PrFacts> {
    let node: Value = serde_json::from_str(stdout).ok()?;
    let number = node.get("number")?.as_u64()?;
    if number != pr.number {
        return None;
    }
    let merged = node.get("merged").and_then(Value::as_bool).unwrap_or(false)
        || node.get("merged_at").is_some_and(|v| !v.is_null());
    let state = match (merged, node.get("state").and_then(Value::as_str)) {
        (true, _) => PrState::Merged,
        (false, Some("closed")) => PrState::Closed,
        _ => PrState::Open,
    };
    Some(PrFacts {
        repo: pr.repo.clone(),
        number,
        title: str_field(&node, "title").unwrap_or_default(),
        url: str_field(&node, "html_url").unwrap_or_else(|| pr.url()),
        state,
        is_draft: node.get("draft").and_then(Value::as_bool).unwrap_or(false),
        base_ref: node
            .pointer("/base/ref")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        head_ref: node
            .pointer("/head/ref")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        review: None,
        checks: CheckState::Unknown,
        mergeable: node
            .get("mergeable_state")
            .and_then(Value::as_str)
            .map(|s| {
                if s == "dirty" {
                    "CONFLICTING".into()
                } else {
                    s.to_ascii_uppercase()
                }
            }),
        is_cross_repo: match (
            node.pointer("/head/repo/full_name").and_then(Value::as_str),
            node.pointer("/base/repo/full_name").and_then(Value::as_str),
        ) {
            (Some(head), Some(base)) => !head.eq_ignore_ascii_case(base),
            // A deleted fork has no head repo: treat as foreign.
            (None, Some(_)) => true,
            _ => false,
        },
        source: crate::manifest::GITHUB_PR_REST.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(repo: &str, number: u64) -> PrRef {
        PrRef {
            repo: repo.into(),
            number,
        }
    }

    #[test]
    fn batches_by_repo_and_rejects_unsafe_repos() {
        let q = graphql_query(&[pr("a/b", 1), pr("a/b", 2), pr("c/d", 3), pr("x\"/y", 4)]).unwrap();
        assert!(
            q.starts_with("query{r0:repository(owner:\"a\",name:\"b\"){p1:pullRequest(number:1)")
        );
        assert!(q.contains("p2:pullRequest(number:2)"));
        assert!(q.contains("r1:repository(owner:\"c\",name:\"d\"){p3:"));
        assert!(!q.contains("x\\\"") && !q.contains("number:4"));
        assert!(graphql_query(&[pr("bad", 1)]).is_none());
    }

    #[test]
    fn parses_graphql_with_partial_nulls() {
        let prs = [pr("a/b", 1), pr("a/b", 2)];
        let out = r#"{"data":{"r0":{"p1":{"number":1,"title":"Base","url":"u1","state":"OPEN","isDraft":true,
            "baseRefName":"main","headRefName":"feat-1","reviewDecision":"APPROVED","mergeable":"MERGEABLE",
            "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"FAILURE"}}}]}},"p2":null}},
            "errors":[{"message":"Could not resolve"}]}"#;
        let facts = parse_graphql(out, &prs);
        assert_eq!(facts.len(), 1);
        let f = &facts[0];
        assert_eq!(
            (f.state, f.is_draft, f.checks),
            (PrState::Open, true, CheckState::Failure)
        );
        assert_eq!(
            (f.base_ref.as_str(), f.head_ref.as_str()),
            ("main", "feat-1")
        );
        assert_eq!(f.key(), "gh-pr:a/b#1");
        assert!(parse_graphql("garbage", &prs).is_empty());
    }

    #[test]
    fn parses_rest_merged_and_rejects_mismatch() {
        let p = pr("a/b", 9);
        let body = r#"{"number":9,"title":"T","html_url":"h","state":"closed","merged":true,"draft":false,
            "base":{"ref":"main"},"head":{"ref":"x"},"mergeable_state":"dirty"}"#;
        let f = parse_rest(body, &p).unwrap();
        assert_eq!(f.state, PrState::Merged);
        assert_eq!(f.mergeable.as_deref(), Some("CONFLICTING"));
        assert!(parse_rest(body, &pr("a/b", 10)).is_none());
        assert!(
            curl_rest_args(&p)
                .unwrap()
                .last()
                .unwrap()
                .ends_with("/repos/a/b/pulls/9")
        );
    }
}
