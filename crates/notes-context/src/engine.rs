//! Resolving entities into facts through the provider chain (gh → curl fallback).
//! Blocking: run on a background executor.

use std::time::Duration;

use crate::{
    entity::{IssueRef, PrRef, ReleaseRef},
    exec::{Exec, display_command},
    github::{self, IssueFacts, PrFacts, ReleaseFacts},
    manifest::{self, ProviderManifest},
    redact::redact,
    tools::{ToolId, ToolInfo},
    usage::ToolRun,
};

const GRAPHQL_BATCH: usize = 30;
/// Most REST requests in one fetch: the unauthenticated GitHub API allows 60 per hour.
pub const REST_LIMIT: usize = 12;

#[derive(Clone, Debug, Default)]
pub struct FetchResult {
    pub facts: Vec<PrFacts>,
    pub releases: Vec<ReleaseFacts>,
    pub issues: Vec<IssueFacts>,
    pub runs: Vec<ToolRun>,
    /// The preferred tool for these entities, when it was not ready (drives `?` pills and
    /// install suggestions).
    pub unavailable: Option<ToolId>,
    /// Keys no provider could resolve.
    pub unresolved: Vec<String>,
    /// Keys not attempted this round (over [`REST_LIMIT`]): neither facts nor failures,
    /// fetch them in a later round.
    pub deferred: Vec<String>,
}

fn ready(tools: &[ToolInfo], id: ToolId) -> Option<&ToolInfo> {
    tools.iter().find(|t| t.id == id && t.status.is_ready())
}

pub fn fetch_pull_requests(
    exec: &dyn Exec,
    tools: &[ToolInfo],
    manifests: &[ProviderManifest],
    prs: &[PrRef],
    now_ms: i64,
) -> FetchResult {
    let mut result = FetchResult::default();
    let mut pending: Vec<PrRef> = Vec::new();
    for pr in prs {
        if !pending.contains(pr) {
            pending.push(pr.clone());
        }
    }
    let chain = manifest::chain_for(manifests, "github_pr");
    if let Some(primary) = chain.first()
        && ready(tools, primary.tool).is_none()
    {
        result.unavailable = Some(primary.tool);
    }
    for provider in chain {
        if pending.is_empty() {
            break;
        }
        let Some(tool) = ready(tools, provider.tool) else {
            continue;
        };
        let Some(path) = tool.path.as_deref() else {
            continue;
        };
        let runs_before = result.runs.len();
        if provider.id == manifest::GITHUB_PR_REST {
            result.deferred = pending.iter().skip(REST_LIMIT).map(PrRef::key).collect();
        }
        let resolved = match provider.id.as_str() {
            manifest::GITHUB_PR_GH => {
                run_graphql(exec, path, provider, &pending, now_ms, &mut result.runs)
            }
            manifest::GITHUB_PR_REST => {
                run_rest(exec, path, provider, &pending, now_ms, &mut result.runs)
            }
            _ => Vec::new(),
        };
        pending.retain(|pr| !resolved.iter().any(|f| f.key() == pr.key()));
        let answered = !resolved.is_empty() || result.runs[runs_before..].iter().any(|r| r.ok);
        result.facts.extend(resolved);
        // A working provider is authoritative: what it couldn't resolve (an issue number, a
        // private repo) won't resolve through a weaker fallback either.
        if answered {
            break;
        }
    }
    result.unresolved = pending
        .iter()
        .map(PrRef::key)
        .filter(|k| !result.deferred.contains(k))
        .collect();
    result
}

/// Pull requests, releases and issues in one pass; all go through the GitHub provider chain.
pub fn fetch_github(
    exec: &dyn Exec,
    tools: &[ToolInfo],
    manifests: &[ProviderManifest],
    prs: &[PrRef],
    releases: &[ReleaseRef],
    issues: &[IssueRef],
    now_ms: i64,
) -> FetchResult {
    let mut result = if prs.is_empty() {
        FetchResult::default()
    } else {
        fetch_pull_requests(exec, tools, manifests, prs, now_ms)
    };
    if !releases.is_empty() {
        let more = fetch_releases(exec, tools, manifests, releases, now_ms);
        result.releases = more.releases;
        result.runs.extend(more.runs);
        result.unresolved.extend(more.unresolved);
        result.deferred.extend(more.deferred);
        result.unavailable = result.unavailable.or(more.unavailable);
    }
    if !issues.is_empty() {
        let more = fetch_issues(exec, tools, manifests, issues, now_ms);
        result.issues = more.issues;
        result.runs.extend(more.runs);
        result.unresolved.extend(more.unresolved);
        result.deferred.extend(more.deferred);
        result.unavailable = result.unavailable.or(more.unavailable);
    }
    result
}

/// Issues through the same chain as pull requests: `gh` GraphQL, then the public REST API
/// through `curl`.
pub fn fetch_issues(
    exec: &dyn Exec,
    tools: &[ToolInfo],
    manifests: &[ProviderManifest],
    issues: &[IssueRef],
    now_ms: i64,
) -> FetchResult {
    let mut result = FetchResult::default();
    let mut pending: Vec<IssueRef> = Vec::new();
    for issue in issues {
        if !pending.contains(issue) {
            pending.push(issue.clone());
        }
    }
    let chain = manifest::chain_for(manifests, "github_pr");
    if let Some(primary) = chain.first()
        && ready(tools, primary.tool).is_none()
    {
        result.unavailable = Some(primary.tool);
    }
    for provider in chain {
        if pending.is_empty() {
            break;
        }
        let Some(path) = ready(tools, provider.tool).and_then(|t| t.path.as_deref()) else {
            continue;
        };
        let runs_before = result.runs.len();
        let rest = provider.id == manifest::GITHUB_PR_REST;
        if rest {
            result.deferred = pending.iter().skip(REST_LIMIT).map(IssueRef::key).collect();
        }
        // (issues asked for, argv, what came back) per command.
        let mut resolved = Vec::new();
        let batches: Vec<&[IssueRef]> = match provider.id.as_str() {
            manifest::GITHUB_PR_GH => pending.chunks(GRAPHQL_BATCH).collect(),
            manifest::GITHUB_PR_REST
                if provider.allow_hosts.iter().any(|h| h == "api.github.com") =>
            {
                pending.chunks(1).take(REST_LIMIT).collect()
            }
            _ => Vec::new(),
        };
        for batch in batches {
            let args = if rest {
                github::curl_issue_args(&batch[0])
            } else {
                github::gh_issue_args(batch)
            };
            let Some(args) = args else {
                continue;
            };
            let timeout = Duration::from_secs(if rest { 10 } else { 20 });
            let (parsed, error) = match exec.run(path, &args, timeout) {
                Ok(out) => {
                    let parsed: Vec<IssueFacts> = if rest {
                        github::parse_issue_rest(&out.stdout, &batch[0])
                            .into_iter()
                            .collect()
                    } else {
                        github::parse_issue_graphql(&out.stdout, batch)
                    };
                    let error = if out.timed_out {
                        Some("timed out".to_owned())
                    } else if parsed.is_empty() {
                        Some(
                            first_line(&out.stderr)
                                .or_else(|| first_line(&out.stdout).filter(|_| rest))
                                .unwrap_or("no data returned")
                                .to_owned(),
                        )
                    } else {
                        None
                    };
                    (parsed, error)
                }
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            result.runs.push(ToolRun {
                tool: provider.tool,
                provider_id: provider.id.clone(),
                purpose: if rest {
                    crate::manifest::PURPOSE_ISSUE_REST.into()
                } else {
                    crate::manifest::PURPOSE_ISSUE_GH.into()
                },
                command: if rest {
                    display_command("curl", &args)
                } else {
                    format!(
                        "{} ({} issue{})",
                        display_command("gh", &args),
                        batch.len(),
                        if batch.len() == 1 { "" } else { "s" }
                    )
                },
                entity_keys: batch.iter().map(IssueRef::key).collect(),
                at_ms: now_ms,
                ok: error.is_none(),
                error: error.map(|e| redact(&e)),
            });
            resolved.extend(parsed);
        }
        pending.retain(|i| !resolved.iter().any(|f| f.key() == i.key()));
        let answered = !resolved.is_empty() || result.runs[runs_before..].iter().any(|r| r.ok);
        result.issues.extend(resolved);
        if answered {
            break;
        }
    }
    result.unresolved = pending
        .iter()
        .map(IssueRef::key)
        .filter(|k| !result.deferred.contains(k))
        .collect();
    result
}

/// Latest (or tagged) releases through the same chain as pull requests: `gh` GraphQL,
/// then the public REST API through `curl`.
pub fn fetch_releases(
    exec: &dyn Exec,
    tools: &[ToolInfo],
    manifests: &[ProviderManifest],
    releases: &[ReleaseRef],
    now_ms: i64,
) -> FetchResult {
    let mut result = FetchResult::default();
    let mut pending: Vec<ReleaseRef> = Vec::new();
    for release in releases {
        if !pending.contains(release) {
            pending.push(release.clone());
        }
    }
    let chain = manifest::chain_for(manifests, "github_pr");
    if let Some(primary) = chain.first()
        && ready(tools, primary.tool).is_none()
    {
        result.unavailable = Some(primary.tool);
    }
    for provider in chain {
        if pending.is_empty() {
            break;
        }
        let Some(path) = ready(tools, provider.tool).and_then(|t| t.path.as_deref()) else {
            continue;
        };
        let runs_before = result.runs.len();
        if provider.id == manifest::GITHUB_PR_REST {
            result.deferred = pending
                .iter()
                .skip(REST_LIMIT)
                .map(ReleaseRef::key)
                .collect();
        }
        let resolved = match provider.id.as_str() {
            manifest::GITHUB_PR_GH => {
                release_graphql(exec, path, provider, &pending, now_ms, &mut result.runs)
            }
            manifest::GITHUB_PR_REST
                if provider.allow_hosts.iter().any(|h| h == "api.github.com") =>
            {
                release_rest(exec, path, provider, &pending, now_ms, &mut result.runs)
            }
            _ => Vec::new(),
        };
        pending.retain(|r| !resolved.iter().any(|f| f.key() == r.key()));
        let answered = !resolved.is_empty() || result.runs[runs_before..].iter().any(|r| r.ok);
        result.releases.extend(resolved);
        if answered {
            break;
        }
    }
    result.unresolved = pending
        .iter()
        .map(ReleaseRef::key)
        .filter(|k| !result.deferred.contains(k))
        .collect();
    result
}

fn release_graphql(
    exec: &dyn Exec,
    path: &std::path::Path,
    provider: &ProviderManifest,
    releases: &[ReleaseRef],
    now_ms: i64,
    runs: &mut Vec<ToolRun>,
) -> Vec<ReleaseFacts> {
    let mut facts = Vec::new();
    for batch in releases.chunks(GRAPHQL_BATCH) {
        let Some(args) = github::gh_release_args(batch) else {
            continue;
        };
        let (parsed, error) = match exec.run(path, &args, Duration::from_secs(20)) {
            Ok(out) => {
                let parsed = github::parse_release_graphql(&out.stdout, batch);
                let error = if out.timed_out {
                    Some("timed out".to_owned())
                } else if parsed.is_empty() {
                    Some(
                        first_line(&out.stderr)
                            .unwrap_or("no data returned")
                            .to_owned(),
                    )
                } else {
                    None
                };
                (parsed, error)
            }
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        runs.push(ToolRun {
            tool: provider.tool,
            provider_id: provider.id.clone(),
            purpose: crate::manifest::PURPOSE_RELEASE_GH.into(),
            command: format!(
                "{} ({} release{})",
                display_command("gh", &args),
                batch.len(),
                if batch.len() == 1 { "" } else { "s" }
            ),
            entity_keys: batch.iter().map(ReleaseRef::key).collect(),
            at_ms: now_ms,
            ok: error.is_none(),
            error: error.map(|e| redact(&e)),
        });
        facts.extend(parsed);
    }
    facts
}

fn release_rest(
    exec: &dyn Exec,
    path: &std::path::Path,
    provider: &ProviderManifest,
    releases: &[ReleaseRef],
    now_ms: i64,
    runs: &mut Vec<ToolRun>,
) -> Vec<ReleaseFacts> {
    let mut facts = Vec::new();
    for release in releases.iter().take(REST_LIMIT) {
        let Some(args) = github::curl_release_args(release) else {
            continue;
        };
        let (parsed, error) = match exec.run(path, &args, Duration::from_secs(10)) {
            Ok(out) => {
                let parsed = github::parse_release_rest(&out.stdout, release);
                let error = parsed.is_none().then(|| {
                    first_line(&out.stderr)
                        .or_else(|| first_line(&out.stdout))
                        .unwrap_or("request failed")
                        .to_owned()
                });
                (parsed, error)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        runs.push(ToolRun {
            tool: provider.tool,
            provider_id: provider.id.clone(),
            purpose: crate::manifest::PURPOSE_RELEASE_REST.into(),
            command: display_command("curl", &args),
            entity_keys: vec![release.key()],
            at_ms: now_ms,
            ok: error.is_none(),
            error: error.map(|e| redact(&e)),
        });
        facts.extend(parsed);
    }
    facts
}

fn run_graphql(
    exec: &dyn Exec,
    path: &std::path::Path,
    provider: &ProviderManifest,
    prs: &[PrRef],
    now_ms: i64,
    runs: &mut Vec<ToolRun>,
) -> Vec<PrFacts> {
    let mut facts = Vec::new();
    for batch in prs.chunks(GRAPHQL_BATCH) {
        let Some(args) = github::gh_graphql_args(batch) else {
            continue;
        };
        let outcome = exec.run(path, &args, Duration::from_secs(20));
        let (batch_facts, error) = match outcome {
            // gh exits non-zero when some PRs don't resolve but still prints the rest.
            Ok(out) => {
                let parsed = github::parse_graphql(&out.stdout, batch);
                let error = if out.timed_out {
                    Some("timed out".to_owned())
                } else if parsed.is_empty() {
                    Some(
                        first_line(&out.stderr)
                            .unwrap_or("no data returned")
                            .to_owned(),
                    )
                } else {
                    None
                };
                (parsed, error)
            }
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        runs.push(ToolRun {
            tool: provider.tool,
            provider_id: provider.id.clone(),
            purpose: provider.purpose.clone(),
            command: format!(
                "{} ({} PR{})",
                display_command("gh", &args),
                batch.len(),
                if batch.len() == 1 { "" } else { "s" }
            ),
            entity_keys: batch.iter().map(PrRef::key).collect(),
            at_ms: now_ms,
            ok: error.is_none(),
            error: error.map(|e| redact(&e)),
        });
        facts.extend(batch_facts);
    }
    facts
}

fn run_rest(
    exec: &dyn Exec,
    path: &std::path::Path,
    provider: &ProviderManifest,
    prs: &[PrRef],
    now_ms: i64,
    runs: &mut Vec<ToolRun>,
) -> Vec<PrFacts> {
    let allowed = provider.allow_hosts.iter().any(|h| h == "api.github.com");
    if !allowed {
        return Vec::new();
    }
    let targets: Vec<&PrRef> = prs.iter().take(REST_LIMIT).collect();
    let outcomes: Vec<(Vec<String>, Option<PrFacts>, Option<String>)> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .filter_map(|pr| {
                    let args = github::curl_rest_args(pr)?;
                    Some(scope.spawn(move || {
                        let out = exec.run(path, &args, Duration::from_secs(10));
                        match out {
                            Ok(out) => {
                                let parsed = github::parse_rest(&out.stdout, pr);
                                let error = parsed.is_none().then(|| {
                                    first_line(&out.stderr)
                                        .or_else(|| first_line(&out.stdout))
                                        .unwrap_or("request failed")
                                        .to_owned()
                                });
                                (args, parsed, error)
                            }
                            Err(error) => (args, None, Some(error.to_string())),
                        }
                    }))
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
    let mut facts = Vec::new();
    let mut keys = Vec::new();
    let mut errors = Vec::new();
    let mut command = String::new();
    for (args, parsed, error) in outcomes {
        if command.is_empty() {
            command = display_command("curl", &args);
        }
        match parsed {
            Some(f) => {
                keys.push(f.key());
                facts.push(f);
            }
            None => errors.extend(error),
        }
    }
    if !command.is_empty() {
        let attempted = targets.len();
        runs.push(ToolRun {
            tool: provider.tool,
            provider_id: provider.id.clone(),
            purpose: provider.purpose.clone(),
            command: if attempted > 1 {
                format!("{command} (+{} more)", attempted - 1)
            } else {
                command
            },
            entity_keys: targets.iter().map(|p| p.key()).collect(),
            at_ms: now_ms,
            ok: errors.is_empty(),
            error: errors.first().map(|e| redact(e)),
        });
    }
    facts
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manifest::builtin_providers,
        tools::{ToolStatus, fake::FakeExec},
    };

    fn tool(id: ToolId, status: ToolStatus) -> ToolInfo {
        ToolInfo {
            id,
            status,
            path: Some(format!("/fake/{}", id.bin()).into()),
        }
    }

    fn ready(id: ToolId) -> ToolInfo {
        tool(
            id,
            ToolStatus::Ready {
                version: "1.0.0".into(),
            },
        )
    }

    fn prs() -> Vec<PrRef> {
        vec![
            PrRef {
                repo: "a/b".into(),
                number: 1,
            },
            PrRef {
                repo: "a/b".into(),
                number: 2,
            },
        ]
    }

    const GQL: &str = r#"{"data":{"r0":{"p1":{"number":1,"title":"one","state":"OPEN","isDraft":false,"baseRefName":"main","headRefName":"f1"},"p2":{"number":2,"title":"two","state":"MERGED","isDraft":false,"baseRefName":"f1","headRefName":"f2"}}}}"#;

    #[test]
    fn uses_gh_when_ready() {
        let mut exec = FakeExec::default();
        exec.responses
            .insert("gh api graphql".into(), FakeExec::ok(GQL));
        let r = fetch_pull_requests(
            &exec,
            &[ready(ToolId::Gh), ready(ToolId::Curl)],
            &builtin_providers(),
            &prs(),
            7,
        );
        assert_eq!(r.facts.len(), 2);
        assert!(r.unavailable.is_none() && r.unresolved.is_empty());
        assert_eq!(r.runs.len(), 1);
        assert!(r.runs[0].ok);
        assert!(
            r.runs[0]
                .command
                .starts_with("gh api graphql -f query=… (2 PRs)")
        );
        assert!(
            exec.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| c.starts_with("gh "))
        );
    }

    #[test]
    fn a_working_primary_is_not_second_guessed_by_the_fallback() {
        let mut exec = FakeExec::default();
        let one = r#"{"data":{"r0":{"p1":{"number":1,"title":"one","state":"OPEN","isDraft":false,"baseRefName":"main","headRefName":"f1"},"p2":null}}}"#;
        exec.responses
            .insert("gh api graphql".into(), FakeExec::ok(one));
        let r = fetch_pull_requests(
            &exec,
            &[ready(ToolId::Gh), ready(ToolId::Curl)],
            &builtin_providers(),
            &prs(),
            7,
        );
        assert_eq!(r.facts.len(), 1);
        assert_eq!(r.unresolved, ["gh-pr:a/b#2"]);
        assert!(
            exec.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.starts_with("curl"))
        );
    }

    #[test]
    fn fetches_releases_with_gh_and_falls_back_to_curl() {
        let releases = [ReleaseRef {
            repo: "a/b".into(),
            tag: None,
        }];
        let mut exec = FakeExec::default();
        exec.responses.insert(
            "gh api graphql -f query=query{x0:repository".into(),
            FakeExec::ok(
                r#"{"data":{"x0":{"nameWithOwner":"a/b","r":{"tagName":"v2","name":"Two","url":"u","publishedAt":"2026-01-01T00:00:00Z","isPrerelease":false,"isDraft":false}}}}"#,
            ),
        );
        exec.responses.insert(
            "curl -sS --fail-with-body --max-time 8 --proto =https -H Accept: application/vnd.github+json -H User-Agent: dendrite-notes https://api.github.com/repos/a/b/releases/latest".into(),
            FakeExec::ok(r#"{"tag_name":"v2","html_url":"h"}"#),
        );
        let gh = fetch_github(
            &exec,
            &[ready(ToolId::Gh), ready(ToolId::Curl)],
            &builtin_providers(),
            &[],
            &releases,
            &[],
            7,
        );
        assert_eq!(gh.releases.len(), 1);
        assert_eq!(gh.releases[0].tag_name, "v2");
        assert_eq!(gh.releases[0].source, manifest::GITHUB_PR_GH);
        assert!(gh.unresolved.is_empty() && gh.unavailable.is_none());

        let curl = fetch_github(
            &exec,
            &[tool(ToolId::Gh, ToolStatus::Missing), ready(ToolId::Curl)],
            &builtin_providers(),
            &[],
            &releases,
            &[],
            7,
        );
        assert_eq!(curl.unavailable, Some(ToolId::Gh));
        assert_eq!(curl.releases[0].source, manifest::GITHUB_PR_REST);
        assert_eq!(curl.releases[0].url, "h");
    }

    #[test]
    fn fetches_issues_with_gh_and_falls_back_to_curl() {
        let issues = [IssueRef {
            repo: "a/b".into(),
            number: 3,
        }];
        let mut exec = FakeExec::default();
        exec.responses.insert(
            "gh api graphql -f query=query{r0:repository(owner:\"a\",name:\"b\"){i3:issue".into(),
            FakeExec::ok(
                r#"{"data":{"r0":{"i3":{"number":3,"title":"Bug","url":"u","state":"OPEN","assignees":{"nodes":[{"login":"ana"}]}}}}}"#,
            ),
        );
        exec.responses.insert(
            "curl -sS --fail-with-body --max-time 8 --proto =https -H Accept: application/vnd.github+json -H User-Agent: dendrite-notes https://api.github.com/repos/a/b/issues/3".into(),
            FakeExec::ok(r#"{"number":3,"state":"closed","html_url":"h"}"#),
        );
        let tools = [ready(ToolId::Gh), ready(ToolId::Curl)];
        let gh = fetch_github(&exec, &tools, &builtin_providers(), &[], &[], &issues, 7);
        assert_eq!(gh.issues.len(), 1);
        assert!(gh.issues[0].is_open && gh.issues[0].assignees == ["ana"]);
        assert!(gh.unresolved.is_empty() && gh.runs[0].command.ends_with("(1 issue)"));

        let tools = [tool(ToolId::Gh, ToolStatus::Missing), ready(ToolId::Curl)];
        let curl = fetch_github(&exec, &tools, &builtin_providers(), &[], &[], &issues, 7);
        assert_eq!(curl.unavailable, Some(ToolId::Gh));
        assert!(!curl.issues[0].is_open && curl.issues[0].url == "h");
    }

    #[test]
    fn rest_defers_what_exceeds_its_per_round_limit() {
        let prs: Vec<PrRef> = (1..=REST_LIMIT as u64 + 3)
            .map(|number| PrRef {
                repo: "a/b".into(),
                number,
            })
            .collect();
        let r = fetch_pull_requests(
            &FakeExec::default(),
            &[tool(ToolId::Gh, ToolStatus::Missing), ready(ToolId::Curl)],
            &builtin_providers(),
            &prs,
            7,
        );
        assert_eq!(r.deferred.len(), 3);
        assert_eq!(r.deferred[0], format!("gh-pr:a/b#{}", REST_LIMIT + 1));
        assert_eq!(r.unresolved.len(), REST_LIMIT, "attempted and failed");
    }

    #[test]
    fn falls_back_to_curl_and_reports_missing_gh() {
        let mut exec = FakeExec::default();
        exec.responses.insert(
            "curl -sS --fail-with-body --max-time 8 --proto =https -H Accept: application/vnd.github+json -H User-Agent: dendrite-notes https://api.github.com/repos/a/b/pulls/1".into(),
            FakeExec::ok(r#"{"number":1,"state":"open","base":{"ref":"main"},"head":{"ref":"f1"}}"#),
        );
        let r = fetch_pull_requests(
            &exec,
            &[tool(ToolId::Gh, ToolStatus::Missing), ready(ToolId::Curl)],
            &builtin_providers(),
            &prs(),
            7,
        );
        assert_eq!(r.unavailable, Some(ToolId::Gh));
        assert_eq!(r.facts.len(), 1);
        assert_eq!(r.unresolved, ["gh-pr:a/b#2"]);
        assert_eq!(r.runs.len(), 1);
        assert!(!r.runs[0].ok, "one of two requests failed");
    }

    #[test]
    fn falls_back_when_gh_fails_and_nothing_runs_without_tools() {
        let mut exec = FakeExec::default();
        exec.responses.insert(
            "gh api graphql".into(),
            FakeExec::fail("HTTP 401: Bad credentials ghp_abcdefghijklmnop1234"),
        );
        let r = fetch_pull_requests(&exec, &[ready(ToolId::Gh)], &builtin_providers(), &prs(), 7);
        assert!(r.facts.is_empty());
        assert_eq!(
            r.runs[0].error.as_deref(),
            Some("HTTP 401: Bad credentials [redacted]")
        );
        let none = fetch_pull_requests(&exec, &[], &builtin_providers(), &prs(), 7);
        assert!(none.runs.is_empty());
        assert_eq!(none.unavailable, Some(ToolId::Gh));
        assert_eq!(none.unresolved.len(), 2);
    }
}
