//! Context engine state for the editor: tool detection, fact fetching, claims, the bell.
//!
//! Recognition is synchronous and cheap (runs whenever the document hash changes); tool
//! detection and fact fetching run on the background executor and never block typing.

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{ClipboardItem, Context, Task, Window};
use notes_context::{
    BlockText, Claim, ClaimPredicate, EntityKind, EntityRef, Exec, IssueFacts, IssueRef,
    Notification, NotificationCenter, NotificationKind, PrFacts, PrPhase, PrRef, PrState,
    ProviderManifest, ReleaseFacts, ReleaseRef, StackCheck, StackInfo, SystemExec, ToolId,
    ToolInfo, ToolNeed, ToolRun, ToolStatus, check_stack_order, compute_stacks, detect_claims,
    detect_tools, fetch_github, infer_default_repo, now_ms, recognize,
};
use notes_domain::{Block, BlockId, BlockKind, NoteId};
use notes_i18n::{t, tn};

use super::Editor;

const RUNS_PER_NOTE: usize = 40;
const FETCH_DEBOUNCE: Duration = Duration::from_millis(700);
/// Soonest the automatic refresh fires again, however short the TTL.
const MIN_REFRESH_DELAY: Duration = Duration::from_secs(15);
/// Facts this close to expiry ride along with a refresh that is happening anyway, so
/// entities fetched at different times converge on one round instead of one timer each.
const COALESCE_MS: i64 = 60_000;
/// REST requests per hour the automatic refresh may spend for the open note. The
/// unauthenticated GitHub API allows 60, shared with everything else on this machine.
const REST_HOURLY_BUDGET: i64 = 40;
const REDETECT_AFTER: Duration = Duration::from_secs(20);
const SNOOZE_MS: i64 = 24 * 60 * 60 * 1000;
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What the engine understood about the open note.
pub(super) struct NoteContext {
    pub note_id: NoteId,
    hash: u64,
    pub block_ids: Vec<BlockId>,
    pub entities: Vec<EntityRef>,
    pub claims: Vec<Claim>,
    pub stacks: HashMap<String, StackInfo>,
    /// claim id → order check, once every item has facts.
    pub checks: HashMap<String, StackCheck>,
}

impl NoteContext {
    pub fn block_index(&self, id: BlockId) -> Option<usize> {
        self.block_ids.iter().position(|b| *b == id)
    }

    pub fn entity_for_block(&self, index: usize) -> Option<&EntityRef> {
        self.entities.iter().find(|e| e.block == index)
    }

    pub fn pr_refs(&self) -> Vec<PrRef> {
        self.entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::GithubPr(pr) => Some(pr.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn issue_refs(&self) -> Vec<IssueRef> {
        self.entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::GithubIssue(issue) => Some(issue.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn release_refs(&self) -> Vec<ReleaseRef> {
        self.entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::GithubRelease(release) => Some(release.clone()),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InstallPhase {
    Confirming,
    Running,
}

#[derive(Default)]
pub(super) struct ToolsCard {
    pub strip_hovered: bool,
    pub card_hovered: bool,
    pub close_job: Option<Task<()>>,
}

impl ToolsCard {
    pub fn open(&self) -> bool {
        self.strip_hovered || self.card_hovered
    }
}

#[derive(Default)]
pub(super) struct ContextState {
    pub exec: Option<Arc<SystemExec>>,
    pub manifests: Vec<ProviderManifest>,
    pub tools: Vec<ToolInfo>,
    tools_checked_at: Option<Instant>,
    pub detecting: bool,
    detect_job: Option<Task<()>>,
    /// entity key → (facts, fetched at ms).
    pub facts: HashMap<String, (PrFacts, i64)>,
    /// release entity key → (facts, fetched at ms).
    pub releases: HashMap<String, (ReleaseFacts, i64)>,
    /// issue entity key → (facts, fetched at ms).
    pub issues: HashMap<String, (IssueFacts, i64)>,
    pub runs: HashMap<NoteId, Vec<ToolRun>>,
    pub note: Option<NoteContext>,
    fetch_job: Option<Task<()>>,
    /// Timer that re-fetches the open note's facts when the oldest one expires.
    refresh_job: Option<Task<()>>,
    pub fetching: bool,
    /// Preferred tool that was unavailable on the last fetch.
    pub unavailable: Option<ToolId>,
    /// Keys the last fetch could not resolve (shown as `?`).
    pub unresolved: HashSet<String>,
    /// When the current `unresolved` set was last attempted (ms), to pace retries.
    unresolved_at: i64,
    /// Keys the last fetch did not get to (REST per-round limit): fetched next round.
    pub deferred: HashSet<String>,
    pub notifications: NotificationCenter,
    pub bell_open: bool,
    pub tools_card: ToolsCard,
    /// note → claim id → confirmed/rejected.
    pub decisions: HashMap<NoteId, HashMap<String, bool>>,
    pub paused: HashSet<NoteId>,
    pub install: HashMap<ToolId, InstallPhase>,
    /// tool → (notes using it, note titles sample) across the library.
    pub needed_by: HashMap<ToolId, Vec<String>>,
    library_scanned: bool,
    /// Ordered-ness of confirmed claims last time facts arrived (to notify on transitions).
    last_order: HashMap<String, bool>,
}

/// Recognizer input for one block: plain text plus link targets.
pub(super) fn block_text(block: &Block) -> BlockText {
    let mut text = block.plain_text();
    if let Some(runs) = block.runs() {
        for run in runs {
            if let Some(link) = &run.marks.link {
                text.push(' ');
                text.push_str(link);
            }
        }
    }
    let is_list = matches!(
        block.kind,
        BlockKind::BulletedList { .. }
            | BlockKind::NumberedList { .. }
            | BlockKind::Checklist { .. }
    );
    BlockText {
        text,
        is_list,
        indent: block.indent(),
    }
}

/// Line-based approximation used for library-wide scans of stored Markdown.
fn markdown_blocks(markdown: &str) -> Vec<BlockText> {
    markdown
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let indent = ((line.len() - trimmed.len()) / 2).min(6) as u8;
            let is_list = trimmed.starts_with("- ")
                || trimmed.starts_with("* ")
                || trimmed
                    .split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            BlockText {
                text: trimmed.to_owned(),
                is_list,
                indent,
            }
        })
        .collect()
}

fn hash_blocks(blocks: &[Block], texts: &[BlockText]) -> u64 {
    let mut h = DefaultHasher::new();
    for (block, text) in blocks.iter().zip(texts) {
        block.id.hash(&mut h);
        text.text.hash(&mut h);
        text.is_list.hash(&mut h);
        text.indent.hash(&mut h);
    }
    h.finish()
}

fn tool_status_notification(
    tool: &ToolInfo,
    needed_by: &[String],
    manifests: &[ProviderManifest],
    now: i64,
) -> Option<Notification> {
    if needed_by.is_empty() {
        return None;
    }
    let need = ToolNeed {
        notes: needed_by.to_vec(),
        purpose: manifests
            .iter()
            .find(|m| m.tool == tool.id && m.enabled)
            .map(|m| m.purpose.clone()),
    };
    let (id, kind) = match &tool.status {
        ToolStatus::Ready { .. } => return None,
        ToolStatus::Missing => (
            format!("tool-missing:{}", tool.id),
            NotificationKind::ToolMissing {
                tool: tool.id,
                need,
            },
        ),
        ToolStatus::NeedsAuth { .. } => (
            format!("tool-auth:{}", tool.id),
            NotificationKind::ToolNeedsAuth {
                tool: tool.id,
                need,
            },
        ),
        ToolStatus::Outdated { found, min } => (
            format!("tool-outdated:{}", tool.id),
            NotificationKind::ToolOutdated {
                tool: tool.id,
                found: found.clone(),
                min: min.clone(),
                need,
            },
        ),
    };
    Some(Notification::new(id, kind, now))
}

/// Title and body of a bell notification in the current interface language, worded from
/// its stored data so a language switch rewords old notifications too.
pub(super) fn notification_text(notification: &Notification) -> (String, String) {
    let need_body = |need: &ToolNeed| {
        let used = match need.notes.as_slice() {
            [] => String::new(),
            [title] => t!(
                "context.notify.used_in_title",
                title = crate::app_state::display_title(title)
            ),
            notes => tn!("context.notify.used_in", count = notes.len()),
        };
        let purpose = need
            .purpose
            .as_deref()
            .map(|p| {
                t!(
                    "context.notify.purpose",
                    purpose = lowercase_first(&purpose_text(p))
                )
            })
            .unwrap_or_default();
        format!("{used}{purpose}.")
    };
    match &notification.kind {
        NotificationKind::ToolMissing { tool, need } => (
            t!("context.notify.tool_missing_title", tool = tool.label()),
            need_body(need),
        ),
        NotificationKind::ToolNeedsAuth { tool, need } => (
            t!("context.notify.tool_auth_title", tool = tool.label()),
            need_body(need),
        ),
        NotificationKind::ToolOutdated {
            tool,
            found,
            min,
            need,
        } => (
            t!(
                "context.notify.tool_outdated_title",
                tool = tool.label(),
                found = found,
                min = min
            ),
            need_body(need),
        ),
        NotificationKind::StackOutOfOrder { note_title, .. } => (
            t!("context.notify.stack_title"),
            t!(
                "context.notify.stack_body",
                title = crate::app_state::display_title(note_title)
            ),
        ),
        NotificationKind::PrStateChanged {
            entity_key,
            pr_title,
            from,
            to,
            ..
        } => {
            let from = phase_text(*from).to_lowercase();
            let title = t!(
                "context.notify.pr_state_title",
                key = entity_key.trim_start_matches("gh-pr:"),
                state = phase_text(*to).to_lowercase()
            );
            let body = if pr_title.is_empty() {
                t!("context.notify.pr_state_from", from = from)
            } else {
                t!(
                    "context.notify.pr_state_body",
                    title = pr_title,
                    from = from
                )
            };
            (title, body)
        }
    }
}

/// "3 min ago" / "hace 3 min" for a timestamp, in the interface language.
pub(super) fn age_text(then_ms: i64, now_ms: i64) -> String {
    match notes_context::Age::between(then_ms, now_ms) {
        notes_context::Age::JustNow => t!("context.age.just_now"),
        notes_context::Age::Minutes(count) => t!("context.age.minutes", count = count),
        notes_context::Age::Hours(count) => t!("context.age.hours", count = count),
        notes_context::Age::Days(count) => t!("context.age.days", count = count),
    }
}

/// A provider's purpose line: built-in ones are translated, user overrides shown as written.
pub(super) fn purpose_text(purpose: &str) -> String {
    match purpose {
        notes_context::PURPOSE_PR_GH => t!("context.purpose.pr_gh"),
        notes_context::PURPOSE_PR_REST => t!("context.purpose.pr_rest"),
        notes_context::PURPOSE_RELEASE_GH => t!("context.purpose.release_gh"),
        notes_context::PURPOSE_RELEASE_REST => t!("context.purpose.release_rest"),
        notes_context::PURPOSE_ISSUE_GH => t!("context.purpose.issue_gh"),
        notes_context::PURPOSE_ISSUE_REST => t!("context.purpose.issue_rest"),
        other => other.to_owned(),
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn tool_notification_ids(tool: ToolId) -> [String; 3] {
    [
        format!("tool-missing:{tool}"),
        format!("tool-auth:{tool}"),
        format!("tool-outdated:{tool}"),
    ]
}

/// Capitalized PR state word ("Merged", "Draft") in the current language.
pub(super) fn pr_state_text(f: &PrFacts) -> String {
    phase_text(f.phase())
}

fn phase_text(phase: PrPhase) -> String {
    match phase {
        PrPhase::Merged => t!("context.state.merged"),
        PrPhase::Closed => t!("context.state.closed"),
        PrPhase::Draft => t!("context.state.draft"),
        PrPhase::Open => t!("context.state.open"),
    }
}

/// Status line shown under a tool's name. Versions come from the tool and stay as they are.
pub(super) fn tool_status_label(status: &ToolStatus) -> String {
    match status {
        ToolStatus::Missing => t!("context.tool.status.missing"),
        ToolStatus::Outdated { found, min } => {
            t!("context.tool.status.outdated", found = found, min = min)
        }
        ToolStatus::NeedsAuth { version } => {
            t!("context.tool.status.needs_auth", version = version)
        }
        ToolStatus::Ready { version } => format!("v{version}"),
    }
}

impl Editor {
    pub(super) fn init_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (manifests, warning) = self.state.provider_manifests();
        self.context.manifests = manifests;
        if let Some(warning) = warning {
            self.status.set_error(warning);
        }
        if let Ok((items, muted)) = self.state.load_notifications() {
            self.context.notifications = NotificationCenter::new(items, muted);
        }
        self.context.decisions = self.state.load_claim_decisions().unwrap_or_default();
        self.context.paused = self.state.load_paused_notes().unwrap_or_default();
        // Tests inject tools and facts; they must never spawn the user's real CLIs.
        if !cfg!(test) {
            self.detect_tools(window, cx);
        }
    }

    /// Resolves PATH (first time) and re-detects every tool in the background.
    pub(super) fn detect_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context.detecting {
            return;
        }
        self.context.detecting = true;
        let existing = self.context.exec.clone();
        let manifests = self.context.manifests.clone();
        let executor = cx.background_executor().clone();
        self.context.detect_job = Some(cx.spawn_in(window, async move |this, cx| {
            let (exec, tools) = executor
                .spawn(async move {
                    let exec = existing.unwrap_or_else(|| Arc::new(SystemExec::discover()));
                    let tools = detect_tools(exec.as_ref(), &manifests);
                    (exec, tools)
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.context.detecting = false;
                editor.context.detect_job = None;
                editor.context.exec = Some(exec);
                editor.apply_tool_detection(tools, window, cx);
                cx.notify();
            });
        }));
    }

    fn apply_tool_detection(
        &mut self,
        tools: Vec<ToolInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let newly_ready: Vec<ToolId> = tools
            .iter()
            .filter(|t| t.status.is_ready())
            .filter(|t| {
                self.context
                    .tools
                    .iter()
                    .any(|old| old.id == t.id && !old.status.is_ready())
            })
            .map(|t| t.id)
            .collect();
        self.context.tools = tools;
        self.context.tools_checked_at = Some(Instant::now());
        if !self.context.library_scanned {
            self.context.library_scanned = true;
            self.scan_library_for_tool_needs();
        }
        self.reconcile_tool_notifications();
        if !newly_ready.is_empty() {
            let names: Vec<&str> = newly_ready.iter().map(|t| t.bin()).collect();
            self.status.set_info(t!(
                "context.status.ready_refreshing",
                tools = names.join(", ")
            ));
            // Facts fetched through a fallback (or not at all) are worth refreshing now.
            self.context
                .facts
                .retain(|_, (f, _)| f.source == notes_context::manifest::GITHUB_PR_GH);
            self.context
                .issues
                .retain(|_, (f, _)| f.source == notes_context::manifest::GITHUB_PR_GH);
            self.context.unresolved.clear();
            self.context.deferred.clear();
            self.schedule_context_fetch(window, cx, true);
        } else {
            self.schedule_context_fetch(window, cx, false);
        }
    }

    /// Which tools the library's notes would use, so install suggestions only appear when
    /// they would actually help.
    fn scan_library_for_tool_needs(&mut self) {
        let Ok(notes) = self.state.all_note_texts() else {
            return;
        };
        let mut titles = Vec::new();
        for (_, title, markdown) in notes {
            let blocks = markdown_blocks(&markdown);
            let default_repo = infer_default_repo(&blocks);
            if !recognize(&blocks, default_repo.as_deref()).is_empty() {
                titles.push(crate::app_state::display_title(&title));
            }
        }
        self.record_need(&titles);
    }

    fn record_need(&mut self, titles: &[String]) {
        let tools: Vec<ToolId> =
            notes_context::manifest::chain_for(&self.context.manifests, "github_pr")
                .iter()
                .map(|m| m.tool)
                .take(1)
                .collect();
        for tool in tools {
            let entry = self.context.needed_by.entry(tool).or_default();
            for title in titles {
                if !entry.contains(title) {
                    entry.push(title.clone());
                }
            }
        }
    }

    fn reconcile_tool_notifications(&mut self) {
        let now = now_ms();
        let tools = self.context.tools.clone();
        for tool in &tools {
            let needed = self
                .context
                .needed_by
                .get(&tool.id)
                .cloned()
                .unwrap_or_default();
            let wanted = tool_status_notification(tool, &needed, &self.context.manifests, now);
            let keep = wanted.as_ref().map(|n| n.id.clone());
            for id in tool_notification_ids(tool.id) {
                if Some(&id) != keep.as_ref()
                    && let Some(resolved) = self.context.notifications.resolve(&id)
                {
                    let _ = self.state.save_notification(&resolved);
                }
            }
            if let Some(notification) = wanted
                && let Some(stored) = self.context.notifications.upsert(notification)
            {
                let _ = self.state.save_notification(&stored);
            }
        }
    }

    /// Re-detects after the user returns to the app, e.g. from installing a tool.
    pub(super) fn on_window_activated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stale = self
            .context
            .tools_checked_at
            .is_none_or(|at| at.elapsed() >= REDETECT_AFTER);
        let any_needed_unready = self.context.tools.iter().any(|t| {
            !t.status.is_ready()
                && self
                    .context
                    .needed_by
                    .get(&t.id)
                    .is_some_and(|n| !n.is_empty())
        });
        if stale && any_needed_unready {
            self.detect_tools(window, cx);
        }
        // Background ticks are skipped while the window is inactive: catch up now.
        self.schedule_context_fetch(window, cx, false);
    }

    /// When the open note's facts next go stale, in ms from now. Merged PRs are final and
    /// never wake the timer on their own.
    pub(super) fn next_refresh_in_ms(&self) -> Option<i64> {
        let ctx = self.context.note.as_ref()?;
        if self.context.paused.contains(&ctx.note_id) {
            return None;
        }
        let now = now_ms();
        let expiries = ctx.entities.iter().filter_map(|e| match &e.kind {
            EntityKind::GithubPr(_) => self
                .context
                .facts
                .get(&e.key)
                .filter(|(f, _)| f.state != PrState::Merged)
                .map(|(f, at)| at + self.fact_ttl_ms(&f.source)),
            EntityKind::GithubRelease(_) => self
                .context
                .releases
                .get(&e.key)
                .map(|(f, at)| at + self.fact_ttl_ms(&f.source)),
            EntityKind::GithubIssue(_) => self
                .context
                .issues
                .get(&e.key)
                .map(|(f, at)| at + self.fact_ttl_ms(&f.source)),
        });
        // Unreadable entities are retried once per TTL of the provider in use.
        let retry = ctx
            .entities
            .iter()
            .any(|e| self.context.unresolved.contains(&e.key))
            .then(|| self.context.unresolved_at + self.retry_ttl_ms());
        // Entities the REST limit pushed out of the last round: next round, right away.
        let deferred = ctx
            .entities
            .iter()
            .any(|e| self.context.deferred.contains(&e.key))
            .then_some(now);
        expiries
            .chain(retry)
            .chain(deferred)
            .map(|at| (at - now).max(0))
            .min()
    }

    /// Arms (or re-arms) the timer that refreshes the open note's facts when they expire, so
    /// PR and release states stay current without editing the note.
    fn arm_context_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(delay_ms) = self.next_refresh_in_ms() else {
            self.context.refresh_job = None;
            return;
        };
        let note_id = self.context.note.as_ref().map(|c| c.note_id);
        let delay = Duration::from_millis(delay_ms as u64).max(MIN_REFRESH_DELAY);
        let executor = cx.background_executor().clone();
        self.context.refresh_job = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(delay).await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.context.refresh_job = None;
                if editor.context.note.as_ref().map(|c| c.note_id) != note_id {
                    return;
                }
                if !window.is_window_active() {
                    // `on_window_activated` refreshes when the user comes back.
                    return;
                }
                let retry_due =
                    now_ms() - editor.context.unresolved_at >= editor.retry_ttl_ms() - COALESCE_MS;
                if retry_due && let Some(ctx) = editor.context.note.as_ref() {
                    for e in &ctx.entities {
                        editor.context.unresolved.remove(&e.key);
                    }
                }
                editor.schedule_context_fetch(window, cx, false);
            });
        }));
    }

    /// Recomputes entities and claims when the document changed; called every render, so it
    /// returns immediately when nothing did.
    pub(super) fn sync_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note_id) = self.state.note.as_ref().map(|n| n.id) else {
            self.context.note = None;
            return;
        };
        let texts: Vec<BlockText> = self.blocks.doc.blocks.iter().map(block_text).collect();
        let hash = hash_blocks(&self.blocks.doc.blocks, &texts);
        if self
            .context
            .note
            .as_ref()
            .is_some_and(|c| c.note_id == note_id && c.hash == hash)
        {
            return;
        }
        let note_changed = self
            .context
            .note
            .as_ref()
            .is_none_or(|c| c.note_id != note_id);
        let default_repo = infer_default_repo(&texts);
        let entities = recognize(&texts, default_repo.as_deref());
        // Claims are about PR lists (stack order); release links never take part.
        let pr_entities: Vec<EntityRef> = entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::GithubPr(_)))
            .cloned()
            .collect();
        let claims = detect_claims(&texts, &pr_entities);
        let missing: Vec<String> = pr_entities
            .iter()
            .map(|e| e.key.clone())
            .filter(|k| !self.context.facts.contains_key(k))
            .collect();
        if !missing.is_empty()
            && let Ok(cached) = self.state.load_pr_facts(&missing)
        {
            for (facts, at) in cached {
                self.context.facts.insert(facts.key(), (facts, at));
            }
        }
        let missing_releases: Vec<String> = entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::GithubRelease(_)))
            .map(|e| e.key.clone())
            .filter(|k| !self.context.releases.contains_key(k))
            .collect();
        if !missing_releases.is_empty()
            && let Ok(cached) = self.state.load_release_facts(&missing_releases)
        {
            for (facts, at) in cached {
                self.context.releases.insert(facts.key(), (facts, at));
            }
        }
        let missing_issues: Vec<String> = entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::GithubIssue(_)))
            .map(|e| e.key.clone())
            .filter(|k| !self.context.issues.contains_key(k))
            .collect();
        if !missing_issues.is_empty()
            && let Ok(cached) = self.state.load_issue_facts(&missing_issues)
        {
            for (facts, at) in cached {
                self.context.issues.insert(facts.key(), (facts, at));
            }
        }
        if !entities.is_empty() {
            let title = self
                .state
                .note
                .as_ref()
                .map(|n| crate::app_state::display_title(&n.title))
                .unwrap_or_else(|| t!("state.untitled"));
            let before = self.context.needed_by.values().map(Vec::len).sum::<usize>();
            self.record_need(&[title]);
            if self.context.needed_by.values().map(Vec::len).sum::<usize>() != before {
                self.reconcile_tool_notifications();
            }
        }
        self.context.note = Some(NoteContext {
            note_id,
            hash,
            block_ids: self.blocks.doc.blocks.iter().map(|b| b.id).collect(),
            entities,
            claims,
            stacks: HashMap::new(),
            checks: HashMap::new(),
        });
        if note_changed {
            self.context.unresolved.clear();
            self.context.deferred.clear();
            self.context.last_order.clear();
        }
        self.recompute_derived(false);
        self.schedule_context_fetch(window, cx, false);
    }

    /// Stack positions and claim checks from the facts currently known.
    fn recompute_derived(&mut self, notify_transitions: bool) {
        let Some(ctx) = self.context.note.as_mut() else {
            return;
        };
        let facts: Vec<PrFacts> = ctx
            .entities
            .iter()
            .filter_map(|e| self.context.facts.get(&e.key).map(|(f, _)| f.clone()))
            .collect();
        ctx.stacks = compute_stacks(&facts);
        ctx.checks = ctx
            .claims
            .iter()
            .filter_map(|claim| {
                check_stack_order(&claim.keys(), &ctx.stacks).map(|check| (claim.id.clone(), check))
            })
            .collect();
        let decisions = self
            .context
            .decisions
            .get(&ctx.note_id)
            .cloned()
            .unwrap_or_default();
        let mut transitions = Vec::new();
        for (claim_id, check) in &ctx.checks {
            if decisions.get(claim_id) != Some(&true) {
                continue;
            }
            let was = self
                .context
                .last_order
                .insert(claim_id.clone(), check.ordered);
            if notify_transitions && was == Some(true) && !check.ordered {
                transitions.push(claim_id.clone());
            }
        }
        let note_id = ctx.note_id;
        if !transitions.is_empty() {
            let title = self
                .state
                .note
                .as_ref()
                .map(|n| n.title.clone())
                .unwrap_or_default();
            let mut n = Notification::new(
                format!("stack-order:{}", note_id.0),
                NotificationKind::StackOutOfOrder {
                    note_id: note_id.0.to_string(),
                    note_title: title,
                },
                now_ms(),
            );
            n.note_id = Some(note_id.0.to_string());
            if let Some(stored) = self.context.notifications.upsert(n) {
                let _ = self.state.save_notification(&stored);
            }
        }
    }

    fn provider_ttl_ms(&self, id: &str, default_secs: u64) -> i64 {
        notes_context::manifest::find(&self.context.manifests, id)
            .map_or(default_secs, |m| m.ttl_secs) as i64
            * 1000
    }

    /// TTL of facts fetched through `gh`.
    pub(super) fn ttl_ms(&self) -> i64 {
        self.provider_ttl_ms(notes_context::manifest::GITHUB_PR_GH, 300)
    }

    /// How long a fact from provider `source` stays fresh. REST facts use their provider's
    /// TTL, stretched so refreshing every REST-backed entity of the open note stays within
    /// [`REST_HOURLY_BUDGET`] requests per hour (40 PRs → hourly, not every 10 minutes).
    pub(super) fn fact_ttl_ms(&self, source: &str) -> i64 {
        use notes_context::manifest::GITHUB_PR_REST;
        if source != GITHUB_PR_REST {
            return self.ttl_ms();
        }
        let gh_missing = self.context.unavailable.is_some();
        let count = self.context.note.as_ref().map_or(1, |ctx| {
            ctx.entities
                .iter()
                .filter(|e| {
                    let source = self
                        .context
                        .facts
                        .get(&e.key)
                        .map(|(f, _)| f.source.as_str())
                        .or_else(|| {
                            self.context
                                .releases
                                .get(&e.key)
                                .map(|(f, _)| f.source.as_str())
                        })
                        .or_else(|| {
                            self.context
                                .issues
                                .get(&e.key)
                                .map(|(f, _)| f.source.as_str())
                        });
                    // Without gh, entities with no facts yet will also go through REST.
                    source.map_or(gh_missing, |s| s == GITHUB_PR_REST)
                })
                .count()
        });
        let budget = count.max(1) as i64 * 3_600_000 / REST_HOURLY_BUDGET;
        self.provider_ttl_ms(GITHUB_PR_REST, 600).max(budget)
    }

    /// A fact fetched at `at` is stale, or close enough to it that it joins this round:
    /// everything due within [`COALESCE_MS`] refreshes together.
    pub(super) fn is_due(&self, source: &str, at: i64, now: i64) -> bool {
        now - at >= self.fact_ttl_ms(source) - COALESCE_MS
    }

    /// Retry interval for entities that could not be read, by the provider in use.
    fn retry_ttl_ms(&self) -> i64 {
        if self.context.unavailable.is_some() {
            self.fact_ttl_ms(notes_context::manifest::GITHUB_PR_REST)
        } else {
            self.ttl_ms()
        }
    }

    /// Fetches facts for entities that are missing or older than their TTL.
    pub(super) fn schedule_context_fetch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        force: bool,
    ) {
        let (Some(exec), Some(ctx)) = (self.context.exec.clone(), self.context.note.as_ref())
        else {
            return;
        };
        if self.context.paused.contains(&ctx.note_id) || self.context.fetch_job.is_some() && !force
        {
            return;
        }
        let now = now_ms();
        let stale = |source: &str, at: i64| self.is_due(source, at, now);
        let prs: Vec<PrRef> = ctx
            .pr_refs()
            .into_iter()
            .filter(|pr| {
                force
                    || self
                        .context
                        .facts
                        .get(&pr.key())
                        .is_none_or(|(f, at)| stale(&f.source, *at))
            })
            .filter(|pr| force || !self.context.unresolved.contains(&pr.key()))
            .collect();
        let releases: Vec<ReleaseRef> = ctx
            .release_refs()
            .into_iter()
            .filter(|r| {
                force
                    || self
                        .context
                        .releases
                        .get(&r.key())
                        .is_none_or(|(f, at)| stale(&f.source, *at))
            })
            .filter(|r| force || !self.context.unresolved.contains(&r.key()))
            .collect();
        let issues: Vec<IssueRef> = ctx
            .issue_refs()
            .into_iter()
            .filter(|i| {
                force
                    || self
                        .context
                        .issues
                        .get(&i.key())
                        .is_none_or(|(f, at)| stale(&f.source, *at))
            })
            .filter(|i| force || !self.context.unresolved.contains(&i.key()))
            .collect();
        if prs.is_empty() && releases.is_empty() && issues.is_empty() {
            self.arm_context_refresh(window, cx);
            return;
        }
        let note_id = ctx.note_id;
        let tools = self.context.tools.clone();
        let manifests = self.context.manifests.clone();
        let executor = cx.background_executor().clone();
        self.context.fetching = true;
        self.context.fetch_job = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(FETCH_DEBOUNCE).await;
            let result = executor
                .spawn(async move {
                    let exec: &dyn Exec = exec.as_ref();
                    fetch_github(exec, &tools, &manifests, &prs, &releases, &issues, now_ms())
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.context.fetch_job = None;
                editor.context.fetching = false;
                editor.apply_fetch(note_id, result);
                editor.refresh_analysis_for_context(window, cx);
                editor.arm_context_refresh(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn apply_fetch(&mut self, note_id: NoteId, result: notes_context::FetchResult) {
        let now = now_ms();
        let mut changed_states = Vec::new();
        for facts in &result.facts {
            let key = facts.key();
            if let Some((old, _)) = self.context.facts.get(&key)
                && old.state != facts.state
            {
                changed_states.push((key.clone(), old.phase(), facts.phase(), facts.title.clone()));
            }
            self.context.facts.insert(key, (facts.clone(), now));
        }
        if let Err(error) = self.state.save_pr_facts(&result.facts, now) {
            self.status.set_error(t!(
                "context.status.cache_error",
                error = super::error_text::localize(&*error)
            ));
        }
        for release in &result.releases {
            self.context
                .releases
                .insert(release.key(), (release.clone(), now));
        }
        if let Err(error) = self.state.save_release_facts(&result.releases, now) {
            self.status.set_error(t!(
                "context.status.cache_error",
                error = super::error_text::localize(&*error)
            ));
        }
        for issue in &result.issues {
            self.context
                .issues
                .insert(issue.key(), (issue.clone(), now));
        }
        if let Err(error) = self.state.save_issue_facts(&result.issues, now) {
            self.status.set_error(t!(
                "context.status.cache_error",
                error = super::error_text::localize(&*error)
            ));
        }
        let runs = self.context.runs.entry(note_id).or_default();
        runs.extend(result.runs);
        if runs.len() > RUNS_PER_NOTE {
            let excess = runs.len() - RUNS_PER_NOTE;
            runs.drain(..excess);
        }
        self.context.unavailable = result.unavailable;
        if !result.unresolved.is_empty() {
            self.context.unresolved_at = now;
        }
        self.context.unresolved.extend(result.unresolved);
        for key in result
            .facts
            .iter()
            .map(PrFacts::key)
            .chain(result.releases.iter().map(ReleaseFacts::key))
            .chain(result.issues.iter().map(IssueFacts::key))
        {
            self.context.deferred.remove(&key);
        }
        self.context.deferred.extend(result.deferred);
        for (key, from, to, pr_title) in changed_states {
            let mut n = Notification::new(
                format!("pr-state:{key}"),
                NotificationKind::PrStateChanged {
                    note_id: note_id.0.to_string(),
                    entity_key: key.clone(),
                    pr_title,
                    from,
                    to,
                },
                now,
            );
            n.note_id = Some(note_id.0.to_string());
            if let Some(stored) = self.context.notifications.upsert(n) {
                let _ = self.state.save_notification(&stored);
            }
        }
        if self
            .context
            .note
            .as_ref()
            .is_some_and(|c| c.note_id == note_id)
        {
            self.recompute_derived(true);
        }
    }

    /// Facts for `note_id` are being fetched (or tools are still being detected) while some
    /// of its entities have none yet.
    pub(super) fn context_pending(&self, note_id: NoteId) -> bool {
        let Some(ctx) = self.context.note.as_ref().filter(|c| c.note_id == note_id) else {
            return false;
        };
        if self.context.paused.contains(&note_id) {
            return false;
        }
        let missing = ctx.entities.iter().any(|e| {
            !self.context.facts.contains_key(&e.key)
                && !self.context.releases.contains_key(&e.key)
                && !self.context.issues.contains_key(&e.key)
                && !self.context.unresolved.contains(&e.key)
        });
        let deferred = ctx
            .entities
            .iter()
            .any(|e| self.context.deferred.contains(&e.key));
        // Deferred entities arrive over the next rounds: wait for all of them rather than
        // analyzing once per round.
        deferred || missing && (self.context.fetching || self.context.exec.is_none() && !cfg!(test))
    }

    /// Re-runs the proactive analysis when the tool facts it would see differ from the ones
    /// the installed analysis saw (e.g. gh answered after the AI had already run).
    pub(super) fn refresh_analysis_for_context(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note_id) = self.state.note.as_ref().map(|n| n.id) else {
            return;
        };
        if self.suggest_job.is_some() || self.ai_context_pending(note_id) {
            // A queued job reads the sidecar when it starts and re-checks when it ends.
            return;
        }
        let sidecar = self.ai_sidecar();
        if sidecar.is_none() {
            return;
        }
        let fp = super::sidecar_fingerprint(sidecar.as_ref());
        if self.analysis_context == Some((note_id, fp)) {
            return;
        }
        if self
            .last_suggested
            .as_ref()
            .is_some_and(|(id, _)| *id == note_id)
        {
            self.last_suggested = None;
        }
        self.schedule_proactive_suggest(window, cx);
    }

    /// Model-facing summary of entities, facts and claims for the open note.
    pub(super) fn context_sidecar(&self) -> Option<serde_json::Value> {
        let ctx = self.context.note.as_ref()?;
        let facts: HashMap<String, PrFacts> = ctx
            .entities
            .iter()
            .filter_map(|e| {
                self.context
                    .facts
                    .get(&e.key)
                    .map(|(f, _)| (e.key.clone(), f.clone()))
            })
            .collect();
        let decisions = self
            .context
            .decisions
            .get(&ctx.note_id)
            .cloned()
            .unwrap_or_default();
        let releases: HashMap<String, ReleaseFacts> = ctx
            .entities
            .iter()
            .filter_map(|e| {
                self.context
                    .releases
                    .get(&e.key)
                    .map(|(f, _)| (e.key.clone(), f.clone()))
            })
            .collect();
        let issues: HashMap<String, IssueFacts> = ctx
            .entities
            .iter()
            .filter_map(|e| {
                self.context
                    .issues
                    .get(&e.key)
                    .map(|(f, _)| (e.key.clone(), f.clone()))
            })
            .collect();
        notes_context::sidecar::build_sidecar(
            &ctx.entities,
            &facts,
            &releases,
            &issues,
            &ctx.stacks,
            &ctx.claims,
            &decisions,
        )
    }

    pub(super) fn claim_decision(&self, claim_id: &str) -> Option<bool> {
        let ctx = self.context.note.as_ref()?;
        self.context
            .decisions
            .get(&ctx.note_id)?
            .get(claim_id)
            .copied()
    }

    pub(super) fn decide_claim(
        &mut self,
        claim_id: String,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(note_id) = self.context.note.as_ref().map(|c| c.note_id) else {
            return;
        };
        self.context
            .decisions
            .entry(note_id)
            .or_default()
            .insert(claim_id, confirmed);
        if let Err(error) = self.state.save_claim_decisions(&self.context.decisions) {
            self.status.set_error(super::error_text::localize(&*error));
        }
        self.recompute_derived(false);
        cx.notify();
    }

    /// Rewrites the list so its PR items follow stack order. Children travel with their item;
    /// other blocks in the list keep their slots. Undoable like any block edit.
    pub(super) fn reorder_by_stack(
        &mut self,
        claim_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ctx) = self.context.note.as_ref() else {
            return;
        };
        let (Some(claim), Some(check)) = (
            ctx.claims.iter().find(|c| c.id == claim_id),
            ctx.checks.get(claim_id),
        ) else {
            return;
        };
        if check.ordered
            || ctx.block_ids
                != self
                    .blocks
                    .doc
                    .blocks
                    .iter()
                    .map(|b| b.id)
                    .collect::<Vec<_>>()
        {
            return;
        }
        let region = claim.list_start..claim.list_end;
        let mut segments: Vec<(Option<String>, Vec<Block>)> = Vec::new();
        let mut idx = region.start;
        while idx < region.end {
            if let Some(item) = claim.items.iter().find(|i| i.blocks.first() == Some(&idx)) {
                let blocks = item
                    .blocks
                    .iter()
                    .map(|&b| self.blocks.doc.blocks[b].clone())
                    .collect();
                segments.push((Some(item.entity_key.clone()), blocks));
                idx += item.blocks.len();
            } else {
                segments.push((None, vec![self.blocks.doc.blocks[idx].clone()]));
                idx += 1;
            }
        }
        let reordered: Vec<Block> =
            notes_context::stack::reorder_segments(&segments, &check.target)
                .into_iter()
                .flatten()
                .collect();
        self.push_block_undo();
        self.blocks.doc.blocks.splice(region, reordered);
        self.commit_block_document(window, cx);
        self.status.set_info(t!("context.status.reordered"));
    }

    pub(super) fn refresh_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context.fetch_job = None;
        self.context.unresolved.clear();
        self.context.deferred.clear();
        self.schedule_context_fetch(window, cx, true);
    }

    pub(super) fn toggle_context_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note_id) = self.context.note.as_ref().map(|c| c.note_id) else {
            return;
        };
        if !self.context.paused.remove(&note_id) {
            self.context.paused.insert(note_id);
            self.context.fetch_job = None;
            self.context.fetching = false;
        }
        if let Err(error) = self.state.save_paused_notes(&self.context.paused) {
            self.status.set_error(super::error_text::localize(&*error));
        }
        self.schedule_context_fetch(window, cx, false);
        cx.notify();
    }

    /// Selects the blocks a purpose used and moves focus to the first one.
    pub(super) fn reveal_entities(
        &mut self,
        keys: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ctx) = self.context.note.as_ref() else {
            return;
        };
        let ids: Vec<BlockId> = ctx
            .entities
            .iter()
            .filter(|e| keys.contains(&e.key))
            .filter_map(|e| ctx.block_ids.get(e.block).copied())
            .collect();
        let Some(&first) = ids.first() else {
            return;
        };
        self.focus_block(first, Some(0), window, cx);
        window.focus(&self.blocks.selection_focus);
        self.blocks.selected_blocks = ids;
        self.blocks.selection_anchor = Some(first);
        cx.notify();
    }

    // ---- Bell actions -------------------------------------------------------------------

    fn persist_notification(&mut self, stored: Option<Notification>) {
        if let Some(n) = stored
            && let Err(error) = self.state.save_notification(&n)
        {
            self.status.set_error(super::error_text::localize(&*error));
        }
    }

    pub(super) fn toggle_bell(&mut self, cx: &mut Context<Self>) {
        self.context.bell_open = !self.context.bell_open;
        if self.context.bell_open {
            for n in self.context.notifications.mark_all_read(now_ms()) {
                let _ = self.state.save_notification(&n);
            }
        }
        cx.notify();
    }

    pub(super) fn dismiss_notification(&mut self, id: &str, cx: &mut Context<Self>) {
        let stored = self.context.notifications.resolve(id);
        self.persist_notification(stored);
        cx.notify();
    }

    pub(super) fn snooze_notification(&mut self, id: &str, cx: &mut Context<Self>) {
        let stored = self.context.notifications.snooze(id, now_ms() + SNOOZE_MS);
        self.persist_notification(stored);
        cx.notify();
    }

    pub(super) fn mute_notification(&mut self, id: &str, cx: &mut Context<Self>) {
        let stored = self.context.notifications.mute(id);
        self.persist_notification(stored);
        if let Err(error) = self
            .state
            .save_muted_notifications(self.context.notifications.muted())
        {
            self.status.set_error(super::error_text::localize(&*error));
        }
        cx.notify();
    }

    pub(super) fn install_hint(&self, tool: ToolId) -> Option<&notes_context::manifest::Install> {
        self.context
            .manifests
            .iter()
            .find(|m| m.tool == tool && (m.install.brew.is_some() || m.install.docs.is_some()))
            .map(|m| &m.install)
    }

    pub(super) fn install_command(&self, tool: ToolId) -> Option<String> {
        let brew = self.install_hint(tool)?.brew.clone()?;
        Some(format!("brew install {brew}"))
    }

    pub(super) fn brew_available(&self) -> bool {
        self.context
            .exec
            .as_ref()
            .is_some_and(|e| e.which("brew").is_some())
    }

    pub(super) fn open_tool_docs(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        if let Some(docs) = self.install_hint(tool).and_then(|i| i.docs.clone()) {
            cx.open_url(&docs);
        }
    }

    /// Two-step install: the first click shows the exact command, the second runs it.
    pub(super) fn install_tool(
        &mut self,
        tool: ToolId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.context.install.get(&tool) {
            Some(InstallPhase::Running) => return,
            None => {
                self.context.install.insert(tool, InstallPhase::Confirming);
                cx.notify();
                return;
            }
            Some(InstallPhase::Confirming) => {}
        }
        let (Some(exec), Some(formula)) = (
            self.context.exec.clone(),
            self.install_hint(tool).and_then(|i| i.brew.clone()),
        ) else {
            return;
        };
        if !formula
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '@' | '/' | '.'))
        {
            self.status
                .set_error(t!("context.status.refuse_formula", formula = formula));
            return;
        }
        let Some(brew) = exec.which("brew") else {
            self.status.set_error(t!("context.status.no_homebrew"));
            self.context.install.remove(&tool);
            return;
        };
        self.context.install.insert(tool, InstallPhase::Running);
        self.status
            .set_info(t!("context.status.installing", tool = tool.label()));
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let out = executor
                .spawn(
                    async move { exec.run(&brew, &["install".into(), formula], INSTALL_TIMEOUT) },
                )
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.context.install.remove(&tool);
                match out {
                    Ok(out) if out.success() => {
                        editor
                            .status
                            .set_info(t!("context.status.installed", tool = tool.label()));
                    }
                    Ok(out) => {
                        let detail = out
                            .stderr
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| t!("context.status.brew_failed"));
                        editor.status.set_error(t!(
                            "context.status.install_failed",
                            error = notes_context::redact::redact(&detail)
                        ));
                    }
                    Err(error) => editor
                        .status
                        .set_error(t!("context.status.install_failed", error = error)),
                }
                editor.detect_tools(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Interactive sign-in can't run headless: open it in Terminal (macOS) or copy it.
    pub(super) fn open_tool_login(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        let Some(login) = self
            .context
            .manifests
            .iter()
            .find(|m| m.tool == tool && m.install.login.is_some())
            .and_then(|m| m.install.login.clone())
        else {
            return;
        };
        let command = login.join(" ");
        let safe = command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '/'));
        if cfg!(target_os = "macos")
            && safe
            && let Some(exec) = self.context.exec.clone()
            && let Some(osascript) = exec.which("osascript")
        {
            let script = format!(
                "tell application \"Terminal\"\nactivate\ndo script \"{command}\"\nend tell"
            );
            cx.background_executor()
                .spawn(async move {
                    let _ = exec.run(&osascript, &["-e".into(), script], Duration::from_secs(10));
                })
                .detach();
            self.status
                .set_info(t!("context.status.finish_in_terminal", command = command));
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
            self.status
                .set_info(t!("context.status.copied_run", command = command));
        }
        cx.notify();
    }

    pub(super) fn open_notification_note(
        &mut self,
        note_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(uuid) = uuid::Uuid::parse_str(note_id) {
            self.context.bell_open = false;
            self.navigate_to(NoteId(uuid), true, window, cx);
        }
    }
}

/// `ClaimPredicate` label for chips, in the current language.
pub(super) fn claim_label(predicate: ClaimPredicate) -> String {
    match predicate {
        ClaimPredicate::OrderedByStack => t!("context.claim.list_ordered"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests run in English: the translated helpers must match notes-context's own texts.
    #[test]
    fn ages_and_builtin_purposes_match_notes_context_in_english() {
        for (then, now) in [(0, 1_000), (0, 120_000), (0, 7_200_000), (0, 400_000_000)] {
            assert_eq!(age_text(then, now), notes_context::format_age(then, now));
        }
        for purpose in [
            notes_context::PURPOSE_PR_GH,
            notes_context::PURPOSE_PR_REST,
            notes_context::PURPOSE_RELEASE_GH,
            notes_context::PURPOSE_RELEASE_REST,
            notes_context::PURPOSE_ISSUE_GH,
            notes_context::PURPOSE_ISSUE_REST,
            "Custom purpose from an override",
        ] {
            assert_eq!(purpose_text(purpose), purpose);
        }
    }

    #[test]
    fn block_text_includes_link_targets_and_list_shape() {
        let mut block = Block::bulleted("Fix auth", 1);
        if let Some(runs) = block.runs_mut() {
            runs[0].marks.link = Some("https://github.com/a/b/pull/5".into());
        }
        let text = block_text(&block);
        assert!(text.is_list);
        assert_eq!(text.indent, 1);
        assert_eq!(recognize(&[text], None)[0].key, "gh-pr:a/b#5");
    }

    #[test]
    fn markdown_scan_spots_pr_lists() {
        let blocks = markdown_blocks("Repo: a/b\n\n- #1 base\n  - child\n1. #2 next");
        assert!(blocks[2].is_list && blocks[3].indent == 1 && blocks[4].is_list);
        let repo = infer_default_repo(&blocks);
        assert_eq!(recognize(&blocks, repo.as_deref()).len(), 2);
    }

    #[test]
    fn tool_notifications_need_a_note_that_uses_the_tool() {
        let manifests = notes_context::builtin_providers();
        let gh = ToolInfo {
            id: ToolId::Gh,
            status: ToolStatus::Missing,
            path: None,
        };
        assert!(tool_status_notification(&gh, &[], &manifests, 1).is_none());
        let n =
            tool_status_notification(&gh, &["Sprint".into(), "Q3".into()], &manifests, 1).unwrap();
        assert_eq!(n.id, "tool-missing:gh");
        let (title, body) = notification_text(&n);
        assert_eq!(title, "GitHub CLI (gh) is not installed");
        assert!(body.starts_with("Would be used in 2 notes to read pull request state"));
        let ready = ToolInfo {
            status: ToolStatus::Ready {
                version: "2.6".into(),
            },
            ..gh
        };
        assert!(tool_status_notification(&ready, &["x".into()], &manifests, 1).is_none());
    }
}
