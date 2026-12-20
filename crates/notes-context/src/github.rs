//! GitHub pull request facts: batched GraphQL through `gh`, REST through `curl` as fallback.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entity::{IssueRef, PrRef, ReleaseRef, valid_repo, valid_tag};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Closed,
    Merged,
}

/// What a reader sees a PR as: drafts are open PRs shown apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrPhase {
    Open,
    Draft,
    Merged,
    Closed,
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
    pub fn phase(&self) -> PrPhase {
        match (self.state, self.is_draft) {
            (PrState::Merged, _) => PrPhase::Merged,
            (PrState::Closed, _) => PrPhase::Closed,
            (PrState::Open, true) => PrPhase::Draft,
            (PrState::Open, false) => PrPhase::Open,
        }
    }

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

/// A repository's latest release (or a specific tag), as a local tool reported it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReleaseFacts {
    pub repo: String,
    /// The tag the note asked for; `None` = latest.
    #[serde(default)]
    pub requested_tag: Option<String>,
    /// `false` when the repository resolved but has no (matching) release.
    pub found: bool,
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    /// ISO 8601, when published.
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub is_prerelease: bool,
    #[serde(default)]
    pub is_draft: bool,
    pub source: String,
}

impl ReleaseFacts {
    pub fn reference(&self) -> ReleaseRef {
        ReleaseRef {
            repo: self.repo.clone(),
            tag: self.requested_tag.clone(),
        }
    }

    pub fn key(&self) -> String {
        self.reference().key()
    }

    /// Milliseconds since the Unix epoch of `published_at`.
    pub fn published_ms(&self) -> Option<i64> {
        parse_iso8601_ms(self.published_at.as_deref()?)
    }
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` (what GitHub returns) → epoch ms. Offsets other than `Z`
/// are not produced by GitHub and are rejected.
pub fn parse_iso8601_ms(text: &str) -> Option<i64> {
    let text = text.trim().strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let time = time.split('.').next()?;
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (hh, mm, ss) = (t.next()??, t.next()??, t.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400) + hh * 3600 + mm * 60 + ss) * 1000)
}

const RELEASE_FIELDS: &str = "tagName name url publishedAt isPrerelease isDraft";

/// One GraphQL document for many release lookups. Repos and tags are validated before
/// interpolation.
pub fn release_graphql_query(releases: &[ReleaseRef]) -> Option<String> {
    let valid: Vec<&ReleaseRef> = releases
        .iter()
        .filter(|r| valid_repo(&r.repo) && r.tag.as_deref().is_none_or(valid_tag))
        .collect();
    if valid.is_empty() {
        return None;
    }
    let mut query = String::from("query{");
    for (i, release) in valid.iter().enumerate() {
        let (owner, name) = release.repo.split_once('/')?;
        let field = match &release.tag {
            Some(tag) => format!("release(tagName:\"{tag}\")"),
            None => "latestRelease".into(),
        };
        query.push_str(&format!(
            "x{i}:repository(owner:\"{owner}\",name:\"{name}\"){{nameWithOwner r:{field}{{{RELEASE_FIELDS}}}}}"
        ));
    }
    query.push('}');
    Some(query)
}

pub fn gh_release_args(releases: &[ReleaseRef]) -> Option<Vec<String>> {
    Some(vec![
        "api".into(),
        "graphql".into(),
        "-f".into(),
        format!("query={}", release_graphql_query(releases)?),
    ])
}

/// Field names of a release object in each API.
#[derive(Clone, Copy)]
struct ReleaseKeys {
    tag: &'static str,
    published: &'static str,
    prerelease: &'static str,
    draft: &'static str,
    url: &'static str,
}

const GRAPHQL_KEYS: ReleaseKeys = ReleaseKeys {
    tag: "tagName",
    published: "publishedAt",
    prerelease: "isPrerelease",
    draft: "isDraft",
    url: "url",
};

const REST_KEYS: ReleaseKeys = ReleaseKeys {
    tag: "tag_name",
    published: "published_at",
    prerelease: "prerelease",
    draft: "draft",
    url: "html_url",
};

fn release_from_node(
    release: &ReleaseRef,
    node: Option<&Value>,
    source: &str,
    keys: &ReleaseKeys,
) -> ReleaseFacts {
    let ReleaseKeys {
        tag: tag_key,
        published: published_key,
        prerelease: prerelease_key,
        draft: draft_key,
        url: url_key,
    } = *keys;
    let node = node.filter(|v| v.is_object());
    ReleaseFacts {
        repo: release.repo.clone(),
        requested_tag: release.tag.clone(),
        found: node.is_some(),
        tag_name: node.and_then(|n| str_field(n, tag_key)).unwrap_or_default(),
        name: node.and_then(|n| str_field(n, "name")).unwrap_or_default(),
        url: node
            .and_then(|n| str_field(n, url_key))
            .unwrap_or_else(|| release.url()),
        published_at: node.and_then(|n| str_field(n, published_key)),
        is_prerelease: node
            .and_then(|n| n.get(prerelease_key))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_draft: node
            .and_then(|n| n.get(draft_key))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        source: source.into(),
    }
}

/// Parses `gh api graphql` output for [`release_graphql_query`]. A repository that
/// resolved without a release yields `found: false`; an unresolved repository is skipped.
pub fn parse_release_graphql(stdout: &str, releases: &[ReleaseRef]) -> Vec<ReleaseFacts> {
    let Ok(root) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    let Some(data) = root.get("data") else {
        return Vec::new();
    };
    releases
        .iter()
        .filter(|r| valid_repo(&r.repo) && r.tag.as_deref().is_none_or(valid_tag))
        .enumerate()
        .filter_map(|(i, release)| {
            let repo = data.get(format!("x{i}")).filter(|v| v.is_object())?;
            Some(release_from_node(
                release,
                repo.get("r"),
                crate::manifest::GITHUB_PR_GH,
                &GRAPHQL_KEYS,
            ))
        })
        .collect()
}

pub fn release_rest_url(release: &ReleaseRef) -> Option<String> {
    if !valid_repo(&release.repo) {
        return None;
    }
    Some(match &release.tag {
        Some(tag) if valid_tag(tag) => format!(
            "https://api.github.com/repos/{}/releases/tags/{tag}",
            release.repo
        ),
        Some(_) => return None,
        None => format!(
            "https://api.github.com/repos/{}/releases/latest",
            release.repo
        ),
    })
}

pub fn curl_release_args(release: &ReleaseRef) -> Option<Vec<String>> {
    let mut args = curl_rest_args(&PrRef {
        repo: release.repo.clone(),
        number: 1,
    })?;
    *args.last_mut()? = release_rest_url(release)?;
    Some(args)
}

/// REST answers 404 both for "no release" and "no repo": only a real release resolves.
pub fn parse_release_rest(stdout: &str, release: &ReleaseRef) -> Option<ReleaseFacts> {
    let node: Value = serde_json::from_str(stdout).ok()?;
    node.get("tag_name")?.as_str()?;
    Some(release_from_node(
        release,
        Some(&node),
        crate::manifest::GITHUB_PR_REST,
        &REST_KEYS,
    ))
}

/// An issue, as a local tool reported it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IssueFacts {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub is_open: bool,
    /// Why it was closed: `COMPLETED`, `NOT_PLANNED`, `DUPLICATE`, when known.
    #[serde(default)]
    pub state_reason: Option<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub source: String,
}

impl IssueFacts {
    pub fn key(&self) -> String {
        IssueRef {
            repo: self.repo.clone(),
            number: self.number,
        }
        .key()
    }

    /// Closed without being done (not planned, duplicate).
    pub fn is_dropped(&self) -> bool {
        !self.is_open
            && matches!(
                self.state_reason.as_deref(),
                Some("NOT_PLANNED" | "DUPLICATE")
            )
    }
}

const ISSUE_FIELDS: &str = "number title url state stateReason assignees(first:10){nodes{login}} labels(first:10){nodes{name}}";

/// One GraphQL document for many issues, grouped by repository with aliases. Repos are
/// validated before interpolation; numbers are integers.
pub fn issue_graphql_query(issues: &[IssueRef]) -> Option<String> {
    let mut by_repo: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for issue in issues {
        if valid_repo(&issue.repo) {
            by_repo
                .entry(issue.repo.as_str())
                .or_default()
                .push(issue.number);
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
                "i{number}:issue(number:{number}){{{ISSUE_FIELDS}}}"
            ));
        }
        query.push('}');
    }
    query.push('}');
    Some(query)
}

pub fn gh_issue_args(issues: &[IssueRef]) -> Option<Vec<String>> {
    Some(vec![
        "api".into(),
        "graphql".into(),
        "-f".into(),
        format!("query={}", issue_graphql_query(issues)?),
    ])
}

/// Strings under `key` of each object in the array at `pointer`.
fn names_at(node: &Value, pointer: &str, key: &str) -> Vec<String> {
    node.pointer(pointer)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|i| str_field(i, key)).collect())
        .unwrap_or_default()
}

/// Parses `gh api graphql` output for [`issue_graphql_query`]. Numbers that are not issues
/// (null nodes) are skipped.
pub fn parse_issue_graphql(stdout: &str, issues: &[IssueRef]) -> Vec<IssueFacts> {
    let Ok(root) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    let Some(data) = root.get("data") else {
        return Vec::new();
    };
    let mut repos: Vec<&str> = issues
        .iter()
        .filter(|i| valid_repo(&i.repo))
        .map(|i| i.repo.as_str())
        .collect();
    repos.sort_unstable();
    repos.dedup();
    let mut facts = Vec::new();
    for (r, repo) in repos.iter().enumerate() {
        let Some(repo_node) = data.get(format!("r{r}")).filter(|v| v.is_object()) else {
            continue;
        };
        for issue in issues.iter().filter(|i| i.repo == *repo) {
            let Some(node) = repo_node
                .get(format!("i{}", issue.number))
                .filter(|v| v.is_object())
            else {
                continue;
            };
            facts.push(IssueFacts {
                repo: issue.repo.clone(),
                number: issue.number,
                title: str_field(node, "title").unwrap_or_default(),
                url: str_field(node, "url").unwrap_or_else(|| issue.url()),
                is_open: node.get("state").and_then(Value::as_str) != Some("CLOSED"),
                state_reason: str_field(node, "stateReason"),
                assignees: names_at(node, "/assignees/nodes", "login"),
                labels: names_at(node, "/labels/nodes", "name"),
                source: crate::manifest::GITHUB_PR_GH.into(),
            });
        }
    }
    facts
}

pub fn curl_issue_args(issue: &IssueRef) -> Option<Vec<String>> {
    let mut args = curl_rest_args(&PrRef {
        repo: issue.repo.clone(),
        number: issue.number,
    })?;
    *args.last_mut()? = format!(
        "https://api.github.com/repos/{}/issues/{}",
        issue.repo, issue.number
    );
    Some(args)
}

pub fn parse_issue_rest(stdout: &str, issue: &IssueRef) -> Option<IssueFacts> {
    let node: Value = serde_json::from_str(stdout).ok()?;
    if node.get("number")?.as_u64()? != issue.number {
        return None;
    }
    Some(IssueFacts {
        repo: issue.repo.clone(),
        number: issue.number,
        title: str_field(&node, "title").unwrap_or_default(),
        url: str_field(&node, "html_url").unwrap_or_else(|| issue.url()),
        is_open: node.get("state").and_then(Value::as_str) != Some("closed"),
        state_reason: str_field(&node, "state_reason").map(|s| s.to_ascii_uppercase()),
        assignees: names_at(&node, "/assignees", "login"),
        labels: names_at(&node, "/labels", "name"),
        source: crate::manifest::GITHUB_PR_REST.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(repo: &str, tag: Option<&str>) -> ReleaseRef {
        ReleaseRef {
            repo: repo.into(),
            tag: tag.map(str::to_owned),
        }
    }

    #[test]
    fn release_query_batches_and_parses_found_missing_and_unresolved() {
        let refs = [rel("a/b", None), rel("c/d", Some("v1.0")), rel("e/f", None)];
        let q = release_graphql_query(&refs).unwrap();
        assert!(q.contains("x0:repository(owner:\"a\",name:\"b\"){nameWithOwner r:latestRelease{"));
        assert!(q.contains(
            "x1:repository(owner:\"c\",name:\"d\"){nameWithOwner r:release(tagName:\"v1.0\"){"
        ));
        assert!(release_graphql_query(&[rel("a/b", Some("v1\""))]).is_none());
        let out = r#"{"data":{"x0":{"nameWithOwner":"a/b","r":{"tagName":"v0.2.0","name":"Second",
            "url":"u","publishedAt":"2026-12-18T10:00:00Z","isPrerelease":false,"isDraft":false}},
            "x1":{"nameWithOwner":"c/d","r":null},"x2":null}}"#;
        let facts = parse_release_graphql(out, &refs);
        assert_eq!(facts.len(), 2);
        assert!(facts[0].found && facts[0].tag_name == "v0.2.0");
        assert_eq!(facts[0].key(), "gh-release:a/b");
        assert_eq!(facts[0].published_ms(), Some(1_797_588_000_000));
        assert!(!facts[1].found);
        assert_eq!(facts[1].key(), "gh-release:c/d@v1.0");
    }

    #[test]
    fn release_rest_needs_a_tag_name() {
        let r = rel("a/b", None);
        let f = parse_release_rest(
            r#"{"tag_name":"v1","name":"One","html_url":"h","prerelease":true,"draft":false,"published_at":"1970-01-02T00:00:00Z"}"#,
            &r,
        )
        .unwrap();
        assert!(f.found && f.is_prerelease && f.url == "h");
        assert_eq!(f.published_ms(), Some(86_400_000));
        assert!(parse_release_rest(r#"{"message":"Not Found"}"#, &r).is_none());
        assert!(
            curl_release_args(&r)
                .unwrap()
                .last()
                .unwrap()
                .ends_with("/repos/a/b/releases/latest")
        );
    }

    #[test]
    fn issue_query_batches_and_parses_graphql_and_rest() {
        let refs = [
            IssueRef {
                repo: "a/b".into(),
                number: 3,
            },
            IssueRef {
                repo: "a/b".into(),
                number: 4,
            },
        ];
        let q = issue_graphql_query(&refs).unwrap();
        assert!(q.starts_with(
            "query{r0:repository(owner:\"a\",name:\"b\"){i3:issue(number:3){number title"
        ));
        let out = r#"{"data":{"r0":{"i3":{"number":3,"title":"Bug","url":"u","state":"CLOSED",
            "stateReason":"NOT_PLANNED","assignees":{"nodes":[{"login":"ana"}]},
            "labels":{"nodes":[{"name":"bug"}]}},"i4":null}}}"#;
        let facts = parse_issue_graphql(out, &refs);
        assert_eq!(facts.len(), 1);
        assert!(!facts[0].is_open && facts[0].is_dropped());
        assert_eq!(facts[0].assignees, ["ana"]);
        assert_eq!(facts[0].key(), "gh-issue:a/b#3");

        let rest = parse_issue_rest(
            r#"{"number":3,"title":"Bug","html_url":"h","state":"open","state_reason":null,
                "assignees":[{"login":"ana"},{"login":"leo"}],"labels":[{"name":"bug"}]}"#,
            &refs[0],
        )
        .unwrap();
        assert!(rest.is_open && rest.assignees.len() == 2 && rest.labels == ["bug"]);
        assert!(parse_issue_rest(r#"{"message":"Not Found"}"#, &refs[0]).is_none());
        assert!(
            curl_issue_args(&refs[0])
                .unwrap()
                .last()
                .unwrap()
                .ends_with("/repos/a/b/issues/3")
        );
    }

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
