//! Deterministic entity recognition. No tools, no model: cheap enough to run on every edit.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// A pull request reference, normalized to `owner/repo` + number.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct PrRef {
    pub repo: String,
    pub number: u64,
}

impl PrRef {
    pub fn key(&self) -> String {
        format!("gh-pr:{}#{}", self.repo.to_ascii_lowercase(), self.number)
    }

    pub fn owner_name(&self) -> Option<(&str, &str)> {
        self.repo.split_once('/')
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }
}

/// An issue reference, normalized to `owner/repo` + number.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct IssueRef {
    pub repo: String,
    pub number: u64,
}

impl IssueRef {
    pub fn key(&self) -> String {
        format!(
            "gh-issue:{}#{}",
            self.repo.to_ascii_lowercase(),
            self.number
        )
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/issues/{}", self.repo, self.number)
    }
}

/// A repository's releases: the latest one, or a specific tag.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ReleaseRef {
    pub repo: String,
    /// `None` = latest release.
    #[serde(default)]
    pub tag: Option<String>,
}

impl ReleaseRef {
    pub fn key(&self) -> String {
        let repo = self.repo.to_ascii_lowercase();
        match &self.tag {
            Some(tag) => format!("gh-release:{repo}@{tag}"),
            None => format!("gh-release:{repo}"),
        }
    }

    pub fn url(&self) -> String {
        match &self.tag {
            Some(tag) => format!("https://github.com/{}/releases/tag/{tag}", self.repo),
            None => format!("https://github.com/{}/releases/latest", self.repo),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntityKind {
    GithubPr(PrRef),
    GithubRelease(ReleaseRef),
    GithubIssue(IssueRef),
}

impl EntityKind {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::GithubPr(_) => "github_pr",
            Self::GithubRelease(_) => "github_release",
            Self::GithubIssue(_) => "github_issue",
        }
    }

    pub fn repo(&self) -> &str {
        match self {
            Self::GithubPr(pr) => &pr.repo,
            Self::GithubRelease(release) => &release.repo,
            Self::GithubIssue(issue) => &issue.repo,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EntityRef {
    pub key: String,
    pub kind: EntityKind,
    /// Index into the block slice the recognizer was given.
    pub block: usize,
}

/// What the recognizer needs to know about one block.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BlockText {
    /// Plain text plus any link targets, so `[Fix auth](https://github.com/o/r/pull/1)` counts.
    pub text: String,
    pub is_list: bool,
    pub indent: u8,
}

impl BlockText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn list(text: impl Into<String>, indent: u8) -> Self {
        Self {
            text: text.into(),
            is_list: true,
            indent,
        }
    }
}

fn is_repo_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// `owner/name` with GitHub-safe characters only. These strings end up inside a GraphQL
/// query, so anything else is rejected rather than escaped.
pub fn valid_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && owner.len() <= 39
        && name.len() <= 100
        && !owner.starts_with(['-', '.'])
        && !name.starts_with('.')
        && owner.chars().all(is_repo_char)
        && name.chars().all(is_repo_char)
}

fn leading_number(text: &str) -> Option<(u64, usize)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    // `#12abc` is not a reference.
    if text[digits..]
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let number: u64 = text[..digits].parse().ok()?;
    (number > 0).then_some((number, digits))
}

/// Release tags end up inside a GraphQL string and a REST path: safe characters only.
pub fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 100
        && !tag.starts_with('.')
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

fn url_tail_segment(text: &str) -> &str {
    let end = text
        .find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace() || c == ')')
        .unwrap_or(text.len());
    &text[..end]
}

/// `github.com/owner/repo/releases[/latest|/tag/v1]` anywhere in `text`.
fn release_refs(text: &str, out: &mut Vec<ReleaseRef>) {
    let mut rest = text;
    while let Some(at) = rest.find("github.com/") {
        let tail = &rest[at + "github.com/".len()..];
        rest = tail;
        let mut parts = tail.splitn(4, '/');
        let (Some(owner), Some(name), Some(kind)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if url_tail_segment(kind) != "releases" {
            continue;
        }
        let repo = format!("{owner}/{name}");
        if !valid_repo(&repo) {
            continue;
        }
        let after = if kind.len() == "releases".len() {
            parts.next().unwrap_or("")
        } else {
            ""
        };
        let tag = after
            .strip_prefix("tag/")
            .map(url_tail_segment)
            .filter(|t| valid_tag(t))
            .map(str::to_owned);
        out.push(ReleaseRef { repo, tag });
    }
}

/// `github.com/owner/repo/<kind>/123` anywhere in `text`, as `(owner/repo, number)`.
fn numbered_url_refs(text: &str, kind: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("github.com/") {
        let tail = &rest[at + "github.com/".len()..];
        rest = tail;
        let mut parts = tail.splitn(4, '/');
        let (Some(owner), Some(name), Some(found), Some(num)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if found != kind {
            continue;
        }
        let repo = format!("{owner}/{name}");
        if !valid_repo(&repo) {
            continue;
        }
        let digits = num.bytes().take_while(u8::is_ascii_digit).count();
        if let Ok(number) = num[..digits].parse::<u64>()
            && number > 0
        {
            out.push((repo, number));
        }
    }
    out
}

/// `github.com/owner/repo/pull/123` anywhere in `text`.
fn url_refs(text: &str, out: &mut Vec<PrRef>) {
    out.extend(
        numbered_url_refs(text, "pull")
            .into_iter()
            .map(|(repo, number)| PrRef { repo, number }),
    );
}

/// `owner/repo#123` and, when a default repo is known, bare `#123`.
fn hash_refs(text: &str, default_repo: Option<&str>, out: &mut Vec<PrRef>) {
    for (at, _) in text.match_indices('#') {
        let Some((number, _)) = leading_number(&text[at + 1..]) else {
            continue;
        };
        let before = &text[..at];
        let token_start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !(is_repo_char(c) || c == '/'))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let token = &before[token_start..];
        if token.is_empty() {
            if let Some(repo) = default_repo {
                out.push(PrRef {
                    repo: repo.to_owned(),
                    number,
                });
            }
        } else if valid_repo(token) {
            out.push(PrRef {
                repo: token.to_owned(),
                number,
            });
        }
    }
}

/// Recognizes entities per block, de-duplicated within a block, in reading order.
pub fn recognize(blocks: &[BlockText], default_repo: Option<&str>) -> Vec<EntityRef> {
    let mut entities = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let mut refs = Vec::new();
        url_refs(&block.text, &mut refs);
        // URLs contain no `#N`, so scanning the same text twice cannot double count.
        hash_refs(&block.text, default_repo, &mut refs);
        let mut releases = Vec::new();
        release_refs(&block.text, &mut releases);
        let kinds = refs
            .into_iter()
            .map(|pr| (pr.key(), EntityKind::GithubPr(pr)))
            .chain(
                releases
                    .into_iter()
                    .map(|r| (r.key(), EntityKind::GithubRelease(r))),
            )
            .chain(
                numbered_url_refs(&block.text, "issues")
                    .into_iter()
                    .map(|(repo, number)| IssueRef { repo, number })
                    .map(|i| (i.key(), EntityKind::GithubIssue(i))),
            );
        let mut seen = Vec::new();
        for (key, kind) in kinds {
            if seen.contains(&key) {
                continue;
            }
            seen.push(key.clone());
            entities.push(EntityRef {
                key,
                kind,
                block: index,
            });
        }
    }
    entities
}

/// The repo bare `#123` refers to: an explicit `repo: owner/name` line, otherwise the only
/// repository the note's explicit references use.
pub fn infer_default_repo(blocks: &[BlockText]) -> Option<String> {
    for block in blocks {
        for line in block.text.lines() {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if let Some(rest) = lower
                .strip_prefix("repo:")
                .or_else(|| lower.strip_prefix("repository:"))
            {
                let offset = trimmed.len() - rest.len();
                let candidate = trimmed[offset..]
                    .trim()
                    .trim_start_matches("https://github.com/")
                    .trim_end_matches('/');
                if valid_repo(candidate) {
                    return Some(candidate.to_owned());
                }
            }
        }
    }
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    for entity in recognize(blocks, None) {
        let EntityKind::GithubPr(pr) = entity.kind else {
            continue;
        };
        counts
            .entry(pr.repo.to_ascii_lowercase())
            .or_insert_with(|| (pr.repo.clone(), 0))
            .1 += 1;
    }
    (counts.len() == 1).then(|| counts.into_values().next().unwrap().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prs(text: &str, default_repo: Option<&str>) -> Vec<String> {
        recognize(&[BlockText::new(text)], default_repo)
            .into_iter()
            .map(|e| e.key)
            .collect()
    }

    #[test]
    fn recognizes_urls_qualified_and_bare_refs() {
        assert_eq!(
            prs("see https://github.com/Acme/api/pull/42/files", None),
            ["gh-pr:acme/api#42"]
        );
        assert_eq!(
            prs("acme/api#7 and acme/web#8", None),
            ["gh-pr:acme/api#7", "gh-pr:acme/web#8"]
        );
        assert_eq!(
            prs("#12 fix login", Some("acme/api")),
            ["gh-pr:acme/api#12"]
        );
        assert!(prs("#12 fix login", None).is_empty());
    }

    #[test]
    fn ignores_non_references() {
        assert!(prs("# Heading", Some("a/b")).is_empty());
        assert!(prs("color #ff0000 and #12abc", Some("a/b")).is_empty());
        assert!(prs("https://github.com/a/b/issuesx/3", None).is_empty());
        // Quotes end a token: only the valid `repo/x` tail is taken.
        assert_eq!(prs("bad\"repo/x#3", None), ["gh-pr:repo/x#3"]);
    }

    #[test]
    fn dedupes_within_a_block() {
        assert_eq!(
            prs("https://github.com/a/b/pull/3 (a/b#3)", None),
            ["gh-pr:a/b#3"]
        );
    }

    #[test]
    fn infers_default_repo_from_directive_or_single_repo() {
        let directive = [BlockText::new("Repo: acme/api"), BlockText::list("#1", 0)];
        assert_eq!(infer_default_repo(&directive).as_deref(), Some("acme/api"));
        let single = [
            BlockText::new("https://github.com/acme/web/pull/1"),
            BlockText::new("acme/web#2"),
        ];
        assert_eq!(infer_default_repo(&single).as_deref(), Some("acme/web"));
        let mixed = [BlockText::new("acme/web#2 acme/api#3")];
        assert_eq!(infer_default_repo(&mixed), None);
    }

    #[test]
    fn recognizes_release_urls() {
        let keys = |text: &str| -> Vec<String> {
            recognize(&[BlockText::new(text)], None)
                .into_iter()
                .map(|e| e.key)
                .collect()
        };
        assert_eq!(
            keys("https://github.com/Acme/Api/releases"),
            ["gh-release:acme/api"]
        );
        assert_eq!(
            keys("see https://github.com/acme/api/releases/latest."),
            ["gh-release:acme/api"]
        );
        assert_eq!(
            keys("https://github.com/acme/api/releases/tag/v1.2.0-rc.1"),
            ["gh-release:acme/api@v1.2.0-rc.1"]
        );
        assert_eq!(
            keys("https://github.com/acme/api/releases/tag/v1\"){x}"),
            ["gh-release:acme/api"]
        );
        assert!(keys("https://github.com/acme/api/releasesx").is_empty());
        // Release links never count towards the default repo for bare `#N`.
        let blocks = [BlockText::new("https://github.com/a/b/releases #3")];
        assert!(infer_default_repo(&blocks).is_none());
    }

    #[test]
    fn recognizes_issue_urls_apart_from_pull_requests() {
        assert_eq!(
            prs("https://github.com/Acme/Api/issues/3#issuecomment-1", None),
            ["gh-issue:acme/api#3"]
        );
        // Issue links never count towards the default repo for bare `#N`.
        let blocks = [BlockText::new("https://github.com/a/b/issues/3 #4")];
        assert!(infer_default_repo(&blocks).is_none());
    }

    #[test]
    fn rejects_repos_that_could_break_a_query() {
        assert!(valid_repo("acme/api.rs"));
        assert!(!valid_repo("acme/api\"){x}"));
        assert!(!valid_repo("-acme/api"));
        assert!(!valid_repo("acme"));
    }
}
