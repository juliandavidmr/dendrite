//! Rendering for the context engine: per-block pills, the top-bar tool badges with their
//! hover card, and the notification bell.

use std::time::Duration;

use gpui::{AnyElement, Context, Hsla, MouseButton, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    tooltip::Tooltip,
};
use notes_context::{
    CheckState, EntityKind, IssueFacts, NotificationKind, PrFacts, PrState, ReleaseFacts, ToolId,
    ToolStatus, ToolUsage, aggregate_usage, now_ms,
};
use notes_domain::{BlockId, TextColor};
use notes_i18n::t;

use super::{
    Editor,
    context::{InstallPhase, pr_state_text, tool_status_label},
    icons, theme,
};

const CARD_CLOSE_DELAY: Duration = Duration::from_millis(220);
pub(super) const TOOLS_CARD_WIDTH: f32 = 340.0;
pub(super) const BELL_PANEL_WIDTH: f32 = 360.0;

fn pill(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    fg: Hsla,
    bg: Hsla,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_1p5()
        .h(px(18.))
        .flex()
        .items_center()
        .rounded(px(theme::RADIUS_PILL))
        .bg(bg)
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .child(text.into())
}

fn tinted(color: TextColor) -> (Hsla, Hsla) {
    let fg = theme::block_text_color(color);
    (fg, fg.opacity(0.12))
}

/// A review decision from GitHub, in words. Unknown values are shown lowercased as they came.
fn review_text(review: &str) -> String {
    match review {
        "APPROVED" => t!("context.review.approved"),
        "CHANGES_REQUESTED" => t!("context.review.changes_requested"),
        other => other.to_lowercase().replace('_', " "),
    }
}

fn facts_tooltip(f: &PrFacts, age: &str) -> String {
    let mut lines = vec![format!("{}#{} · {}", f.repo, f.number, f.title)];
    if !f.base_ref.is_empty() {
        lines.push(format!("{} ← {}", f.base_ref, f.head_ref));
    }
    let state = pr_state_text(f);
    let checks = match f.checks {
        CheckState::Success => t!("context.ci.passing"),
        CheckState::Failure => t!("context.ci.failing"),
        CheckState::Pending => t!("context.ci.running"),
        CheckState::Unknown => t!("context.ci.unknown"),
    };
    lines.push(format!("{state} · {checks}"));
    if let Some(review) = &f.review {
        lines.push(t!("context.review", review = review_text(review)));
    }
    lines.push(t!("context.via", source = f.source, age = age));
    lines.join("\n")
}

fn release_tooltip(r: &ReleaseFacts, age: &str) -> String {
    let mut lines = Vec::new();
    if r.found {
        let title = if r.name.is_empty() || r.name == r.tag_name {
            r.tag_name.clone()
        } else {
            format!("{} · {}", r.tag_name, r.name)
        };
        lines.push(format!("{} · {title}", r.repo));
        if let Some(published) = r.published_ms() {
            lines.push(t!(
                "context.release.published",
                when = super::context::age_text(published, now_ms())
            ));
        } else if r.is_draft {
            lines.push(t!("context.release.draft_not_published"));
        }
        if r.is_prerelease {
            lines.push(t!("context.release.pre_release"));
        }
    } else {
        lines.push(match &r.requested_tag {
            Some(tag) => t!("context.release.no_tag", repo = r.repo, tag = tag),
            None => t!("context.release.none_published", repo = r.repo),
        });
    }
    lines.push(t!("context.via", source = r.source, age = age));
    lines.join("\n")
}

fn issue_tooltip(i: &IssueFacts, age: &str) -> String {
    let mut lines = vec![format!("{}#{} · {}", i.repo, i.number, i.title)];
    lines.push(match (i.is_open, i.state_reason.as_deref()) {
        (true, _) => t!("context.state.open"),
        (false, Some("COMPLETED")) => t!("context.issue.completed"),
        (false, Some("NOT_PLANNED" | "DUPLICATE")) => t!("context.issue.not_planned"),
        (false, _) => t!("context.state.closed"),
    });
    lines.push(if i.assignees.is_empty() {
        t!("context.issue.unassigned")
    } else {
        t!("context.issue.assigned", who = i.assignees.join(", "))
    });
    if !i.labels.is_empty() {
        lines.push(t!("context.issue.labels", labels = i.labels.join(", ")));
    }
    lines.push(t!("context.via", source = i.source, age = age));
    lines.join("\n")
}

/// Pill text and colors for an issue: its state plus who has it.
fn issue_pill(i: &IssueFacts) -> (String, (Hsla, Hsla)) {
    let (state, colors) = if i.is_open {
        (t!("context.state.open"), tinted(TextColor::Green))
    } else if i.is_dropped() {
        (t!("context.issue.not_planned"), tinted(TextColor::Gray))
    } else {
        (t!("context.state.closed"), tinted(TextColor::Purple))
    };
    let label = match i.assignees.as_slice() {
        [] => state,
        [one] => format!("{state} · @{one}"),
        [first, rest @ ..] => format!("{state} · @{first} +{}", rest.len()),
    };
    (label, colors)
}

/// Pill text and colors for a release: tag plus how long ago it shipped.
fn release_pill(r: &ReleaseFacts, now: i64) -> (String, (Hsla, Hsla)) {
    if !r.found {
        return (t!("context.release.no_releases"), tinted(TextColor::Gray));
    }
    let when = r
        .published_ms()
        .map(|at| super::context::age_text(at, now))
        .unwrap_or_else(|| t!("context.release.draft"));
    let label = format!("{} · {when}", r.tag_name);
    let colors = if r.is_prerelease || r.is_draft {
        tinted(TextColor::Amber)
    } else {
        tinted(TextColor::Green)
    };
    (label, colors)
}

impl Editor {
    /// Pills shown at the right of a block: stack position and PR state for PR items, the
    /// claim chip on the sentence that stated the claim, and the reorder action.
    /// `?` when the entity could not be read, `…` while it is being fetched.
    fn push_missing_pill(
        &self,
        key: &str,
        index: usize,
        kind: &EntityKind,
        pills: &mut Vec<AnyElement>,
    ) {
        let unresolved = self.context.unresolved.contains(key);
        let deferred = self.context.deferred.contains(key);
        let missing_tool = self.context.unavailable;
        if !deferred && (unresolved || (missing_tool.is_some() && !self.context.fetching)) {
            let hint = match (missing_tool, kind) {
                (Some(tool), EntityKind::GithubRelease(_)) => {
                    t!("context.hint.install_release", tool = tool.bin())
                }
                (Some(tool), EntityKind::GithubIssue(_)) => {
                    t!("context.hint.install_issue", tool = tool.bin())
                }
                (Some(tool), EntityKind::GithubPr(_)) => {
                    t!("context.hint.install_pr", tool = tool.bin())
                }
                (None, EntityKind::GithubRelease(_)) => t!("context.hint.unreadable_release"),
                (None, EntityKind::GithubIssue(_)) => t!("context.hint.unreadable_issue"),
                (None, EntityKind::GithubPr(_)) => t!("context.hint.unreadable_pr"),
            };
            pills.push(
                pill(
                    ("ctx-unknown", index),
                    "?",
                    theme::ink_muted(),
                    theme::surface_subtle(),
                )
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .into_any_element(),
            );
        } else if deferred || self.context.fetching || self.context.exec.is_none() {
            pills.push(
                pill(
                    ("ctx-loading", index),
                    "…",
                    theme::ink_subtle(),
                    theme::surface_subtle(),
                )
                .into_any_element(),
            );
        }
    }

    /// Whether `block_id` may show context pills (entity, claim or stack warning).
    pub(super) fn has_context_pills(&self, block_id: BlockId) -> bool {
        let Some(ctx) = self.context.note.as_ref() else {
            return false;
        };
        let Some(index) = ctx.block_index(block_id) else {
            return false;
        };
        ctx.entity_for_block(index).is_some()
            || ctx.claims.iter().any(|c| {
                c.source_block == index
                    || c.items.first().and_then(|i| i.blocks.first()) == Some(&index)
            })
    }

    pub(super) fn render_context_pills(
        &self,
        block_id: BlockId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ctx = self.context.note.as_ref()?;
        let index = ctx.block_index(block_id)?;
        let paused = self.context.paused.contains(&ctx.note_id);
        let mut pills: Vec<AnyElement> = Vec::new();
        let now = now_ms();

        // Claim chip on the stating sentence.
        for claim in ctx.claims.iter().filter(|c| c.source_block == index) {
            let decision = self.claim_decision(&claim.id);
            if decision == Some(false) {
                continue;
            }
            let label = super::context::claim_label(claim.predicate);
            if decision == Some(true) {
                pills.push(
                    pill(
                        ("claim-ok", index),
                        format!("📌 {label}"),
                        theme::ink_muted(),
                        theme::surface_subtle(),
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("context.claim.ok_tooltip")).build(window, cx)
                    })
                    .into_any_element(),
                );
                continue;
            }
            let yes_id = claim.id.clone();
            let no_id = claim.id.clone();
            pills.push(
                div()
                    .id(("claim-chip", index))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .pl_2()
                    .pr_0p5()
                    .h(px(22.))
                    .rounded(px(theme::RADIUS_PILL))
                    .border_1()
                    .border_color(theme::tint_warm_border())
                    .bg(theme::tint_warm())
                    .text_size(px(11.5))
                    .text_color(theme::claude_warm())
                    .child(format!(
                        "📌 {}",
                        t!("context.claim.understood", label = label.to_lowercase())
                    ))
                    .child(
                        Button::new(("claim-yes", index))
                            .label(t!("context.claim.yes"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.decide_claim(yes_id.clone(), true, cx);
                            })),
                    )
                    .child(
                        Button::new(("claim-no", index))
                            .label(t!("context.claim.no"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.decide_claim(no_id.clone(), false, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }

        // Out-of-order warning with the reorder action, on the list's first item.
        for claim in ctx
            .claims
            .iter()
            .filter(|c| c.items.first().and_then(|i| i.blocks.first()) == Some(&index))
        {
            if self.claim_decision(&claim.id) == Some(false) {
                continue;
            }
            if let Some(check) = ctx.checks.get(&claim.id).filter(|c| !c.ordered) {
                let id = claim.id.clone();
                let direction = match check.direction {
                    notes_context::StackDirection::BottomUp => t!("context.stack.base_first"),
                    notes_context::StackDirection::TopDown => t!("context.stack.tip_first"),
                };
                pills.push(
                    pill(
                        ("stack-reorder", index),
                        t!("context.stack.out_of_order"),
                        theme::danger(),
                        theme::tint_danger(),
                    )
                    .cursor_pointer()
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .hover(|s| s.border_color(theme::danger().opacity(0.4)))
                    .tooltip(move |window, cx| {
                        Tooltip::new(t!("context.stack.reorder_tooltip", direction = direction))
                            .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.reorder_by_stack(&id, window, cx);
                    }))
                    .into_any_element(),
                );
            }
        }

        if let Some(entity) = ctx.entity_for_block(index)
            && !paused
        {
            let key = entity.key.clone();
            let is_release = matches!(entity.kind, EntityKind::GithubRelease(_));
            match self.context.releases.get(&key).filter(|_| is_release) {
                Some((release, at)) => {
                    let tip = release_tooltip(release, &super::context::age_text(*at, now));
                    let (label, (fg, bg)) = release_pill(release, now);
                    pills.push(
                        pill(("ctx-release", index), label, fg, bg)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .into_any_element(),
                    );
                }
                None if is_release => {
                    self.push_missing_pill(&key, index, &entity.kind, &mut pills);
                }
                None => {}
            }
            let is_issue = matches!(entity.kind, EntityKind::GithubIssue(_));
            match self.context.issues.get(&key).filter(|_| is_issue) {
                Some((issue, at)) => {
                    let tip = issue_tooltip(issue, &super::context::age_text(*at, now));
                    let (label, (fg, bg)) = issue_pill(issue);
                    pills.push(
                        pill(("ctx-issue", index), label, fg, bg)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .into_any_element(),
                    );
                }
                None if is_issue => {
                    self.push_missing_pill(&key, index, &entity.kind, &mut pills);
                }
                None => {}
            }
            let is_pr = matches!(entity.kind, EntityKind::GithubPr(_));
            match self.context.facts.get(&key).filter(|_| is_pr) {
                Some((facts, at)) => {
                    let age = super::context::age_text(*at, now);
                    let tip = facts_tooltip(facts, &age);
                    if let Some(stack) = ctx.stacks.get(&key).filter(|s| s.total > 1) {
                        let multi = ctx
                            .stacks
                            .values()
                            .filter(|s| s.total > 1)
                            .map(|s| s.stack)
                            .collect::<std::collections::HashSet<_>>()
                            .len()
                            > 1;
                        let label = if multi {
                            format!(
                                "{}·{}/{}",
                                (b'A' + (stack.stack % 26) as u8) as char,
                                stack.position,
                                stack.total
                            )
                        } else {
                            format!("{}/{}", stack.position, stack.total)
                        };
                        let in_claim = ctx.claims.iter().any(|c| {
                            c.items.iter().any(|i| i.entity_key == key)
                                && self.claim_decision(&c.id) != Some(false)
                        });
                        let (fg, bg) = if in_claim {
                            (theme::claude_warm(), theme::tint_warm())
                        } else {
                            (theme::ink_secondary(), theme::surface_subtle())
                        };
                        let stack_tip = t!(
                            "context.stack.position",
                            position = stack.position,
                            total = stack.total,
                            tip = tip
                        );
                        pills.push(
                            pill(("ctx-stack", index), label, fg, bg)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(stack_tip.clone()).build(window, cx)
                                })
                                .into_any_element(),
                        );
                    }
                    let state = match (facts.state, facts.is_draft) {
                        (PrState::Merged, _) => {
                            Some((pr_state_text(facts), tinted(TextColor::Purple)))
                        }
                        (PrState::Closed, _) => {
                            Some((pr_state_text(facts), tinted(TextColor::Gray)))
                        }
                        (_, true) => Some((pr_state_text(facts), tinted(TextColor::Gray))),
                        // Always say what gh found, even with no CI or review to report.
                        _ => Some((pr_state_text(facts), tinted(TextColor::Green))),
                    };
                    if let Some((label, (fg, bg))) = state {
                        let tip = tip.clone();
                        pills.push(
                            pill(("ctx-state", index), label, fg, bg)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .into_any_element(),
                        );
                    }
                    if facts.state == PrState::Open {
                        let ci = match facts.checks {
                            CheckState::Failure => {
                                Some(("CI ✗", (theme::danger(), theme::tint_danger())))
                            }
                            CheckState::Pending => Some(("CI …", tinted(TextColor::Amber))),
                            CheckState::Success => Some(("CI ✓", tinted(TextColor::Green))),
                            CheckState::Unknown => None,
                        };
                        if let Some((label, (fg, bg))) = ci {
                            let tip = tip.clone();
                            pills.push(
                                pill(("ctx-ci", index), label, fg, bg)
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                    .into_any_element(),
                            );
                        }
                        let review = match facts.review.as_deref() {
                            Some("CHANGES_REQUESTED") => Some((
                                t!("context.review.changes_requested"),
                                (theme::danger(), theme::tint_danger()),
                            )),
                            Some("APPROVED") => {
                                Some((t!("context.review.approved"), tinted(TextColor::Green)))
                            }
                            _ => None,
                        };
                        if let Some((label, (fg, bg))) = review {
                            pills.push(
                                pill(("ctx-review", index), label, fg, bg).into_any_element(),
                            );
                        }
                        if facts.mergeable.as_deref() == Some("CONFLICTING") {
                            pills.push(
                                pill(
                                    ("ctx-conflict", index),
                                    t!("context.pill.conflicts"),
                                    theme::danger(),
                                    theme::tint_danger(),
                                )
                                .into_any_element(),
                            );
                        }
                    }
                }
                None if is_pr => {
                    self.push_missing_pill(&key, index, &entity.kind, &mut pills);
                }
                None => {}
            }
        }

        let widths = self.blocks.context_pill_widths.clone();
        let editor = cx.entity().downgrade();
        // Records the rendered width so the next layout knows whether the pills still fit
        // after the line's last character.
        let probe = gpui::canvas(
            move |bounds, _, cx| {
                if widths.borrow_mut().insert(block_id, bounds.size.width)
                    != Some(bounds.size.width)
                {
                    let editor = editor.clone();
                    cx.defer(move |cx| {
                        editor.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        (!pills.is_empty()).then(|| {
            div()
                .relative()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .child(probe)
                .children(pills)
                .into_any_element()
        })
    }

    /// Usage for the open note, plus the preferred tool when it was unavailable.
    fn note_tool_usage(&self) -> (Vec<ToolUsage>, Option<ToolId>) {
        let Some(ctx) = self.context.note.as_ref() else {
            return (Vec::new(), None);
        };
        let usage = self
            .context
            .runs
            .get(&ctx.note_id)
            .map(|runs| aggregate_usage(runs))
            .unwrap_or_default();
        let missing = self
            .context
            .unavailable
            .filter(|_| !ctx.entities.is_empty())
            .filter(|tool| !usage.iter().any(|u| u.tool == *tool));
        (usage, missing)
    }

    fn tool_info(&self, tool: ToolId) -> Option<&notes_context::ToolInfo> {
        self.context.tools.iter().find(|t| t.id == tool)
    }

    fn set_tools_hover(
        &mut self,
        strip: Option<bool>,
        card: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.context.tools_card;
        let was_open = state.open();
        if let Some(h) = strip {
            state.strip_hovered = h;
        }
        if let Some(h) = card {
            state.card_hovered = h;
        }
        if state.open() {
            state.close_job = None;
            if !was_open {
                cx.notify();
            }
            return;
        }
        // Leaving the badges toward the card crosses a small gap: close after a delay.
        let executor = cx.background_executor().clone();
        state.close_job = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(CARD_CLOSE_DELAY).await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.context.tools_card.close_job = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn tools_card_visible(&self) -> bool {
        let card = &self.context.tools_card;
        card.open() || card.close_job.is_some()
    }

    /// Subtle badges for tools that fed this note. Hover shows what each was used for.
    pub(super) fn render_tools_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (usage, missing) = self.note_tool_usage();
        if usage.is_empty() && missing.is_none() {
            return None;
        }
        let now = now_ms();
        let ttl = notes_context::manifest::find(
            &self.context.manifests,
            notes_context::manifest::GITHUB_PR_GH,
        )
        .map_or(300, |m| m.ttl_secs) as i64
            * 1000;
        let fetching = self.context.fetching;
        let mut badges: Vec<AnyElement> = Vec::new();
        let shown = usage.iter().take(4);
        for (i, u) in shown.enumerate() {
            let dot = if fetching {
                Some(theme::claude_warm())
            } else if u.failing {
                Some(theme::danger())
            } else if now - u.last_run_ms >= ttl {
                Some(theme::ink_subtle())
            } else {
                None
            };
            badges.push(tool_badge(("ctx-tool", i), u.tool, dot, false));
        }
        if let Some(tool) = missing {
            badges.push(tool_badge(
                ("ctx-tool-missing", 0usize),
                tool,
                Some(theme::block_text_color(TextColor::Amber)),
                true,
            ));
        }
        let extra = usage.len().saturating_sub(4);
        Some(
            div()
                .id("context-tools-strip")
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .h(px(28.))
                .rounded(px(theme::RADIUS_MD))
                .cursor_default()
                .when(self.context.tools_card.open(), |d| {
                    d.bg(theme::sidebar_hover())
                })
                .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                    this.set_tools_hover(Some(*hovered), None, window, cx);
                }))
                .children(badges)
                .when(extra > 0, |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::ink_subtle())
                            .child(format!("+{extra}")),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn render_tools_card(
        &self,
        right: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.tools_card_visible() {
            return None;
        }
        let (usage, missing) = self.note_tool_usage();
        if usage.is_empty() && missing.is_none() {
            return None;
        }
        let ctx = self.context.note.as_ref()?;
        let paused = self.context.paused.contains(&ctx.note_id);
        let now = now_ms();
        let mut sections: Vec<AnyElement> = Vec::new();
        for (ti, u) in usage.iter().enumerate() {
            let status = self
                .tool_info(u.tool)
                .map(|t| tool_status_label(&t.status))
                .unwrap_or_default();
            let mut section = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tool_header(u.tool, status));
            for (pi, purpose) in u.purposes.iter().enumerate() {
                let keys = purpose.entity_keys.clone();
                let count = keys.len();
                let dot = if purpose.ok {
                    theme::block_text_color(TextColor::Green)
                } else {
                    theme::danger()
                };
                section = section.child(
                    div()
                        .pl_1()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().size(px(6.)).rounded_full().bg(dot).flex_shrink_0())
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.5))
                                        .text_color(theme::ink())
                                        .child(super::context::purpose_text(&purpose.text)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .text_color(theme::ink_subtle())
                                        .child(super::context::age_text(purpose.last_run_ms, now)),
                                ),
                        )
                        .child(
                            div()
                                .pl(px(12.))
                                .text_size(px(11.))
                                .font_family(theme::FONT_MONO)
                                .text_color(theme::ink_muted())
                                .truncate()
                                .child(purpose.command.clone()),
                        )
                        .when_some(purpose.error.clone(), |d, error| {
                            d.child(
                                div()
                                    .pl(px(12.))
                                    .text_size(px(11.))
                                    .text_color(theme::danger())
                                    .child(error),
                            )
                        })
                        .child(
                            div()
                                .id(("ctx-reveal", ti * 100 + pi))
                                .ml(px(12.))
                                .text_size(px(11.5))
                                .text_color(theme::link_blue())
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(t!("context.reveal", count = count))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.reveal_entities(&keys, window, cx);
                                })),
                        ),
                );
            }
            sections.push(section.into_any_element());
        }
        if let Some(tool) = missing {
            let status = self
                .tool_info(tool)
                .map(|t| t.status.clone())
                .unwrap_or(ToolStatus::Missing);
            let reason = match &status {
                ToolStatus::NeedsAuth { .. } => t!("context.tool.reason.not_signed_in"),
                ToolStatus::Outdated { .. } => t!("context.tool.reason.too_old"),
                _ => t!("context.tool.reason.not_installed"),
            };
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(tool_header(tool, tool_status_label(&status)))
                    .child(
                        div()
                            .pl_1()
                            .text_size(px(12.))
                            .text_color(theme::ink_muted())
                            .child(reason),
                    )
                    .child(self.tool_fix_buttons(tool, &status, "card", cx))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("context-tools-card")
                .absolute()
                .top(px(theme::TOP_BAR_HEIGHT - 6.))
                .right(px(right))
                .w(px(TOOLS_CARD_WIDTH))
                .p_3()
                .rounded(px(theme::RADIUS_LG))
                .bg(theme::surface_elevated())
                .border_1()
                .border_color(theme::border_card())
                .shadow(theme::shadow_popover())
                .flex()
                .flex_col()
                .gap_3()
                .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                    this.set_tools_hover(None, Some(*hovered), window, cx);
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(theme::ink_muted())
                        .child(t!("context.tools.title")),
                )
                .children(sections)
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme::border_subtle())
                        .flex()
                        .gap_1()
                        .child(
                            Button::new("ctx-refresh")
                                .label(t!("context.button.refresh"))
                                .ghost()
                                .xsmall()
                                .disabled(paused)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.refresh_context(window, cx)
                                })),
                        )
                        .child(
                            Button::new("ctx-pause")
                                .label(if paused {
                                    t!("context.button.resume")
                                } else {
                                    t!("context.button.pause")
                                })
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_context_pause(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Install / sign-in / copy / docs buttons for a tool that isn't ready.
    fn tool_fix_buttons(
        &self,
        tool: ToolId,
        status: &ToolStatus,
        scope: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div().flex().flex_wrap().gap_1();
        let key = |name: &'static str| SharedString::from(format!("{scope}-{name}-{tool}"));
        match status {
            ToolStatus::NeedsAuth { .. } => {
                row = row.child(
                    Button::new(key("login"))
                        .label(t!("context.button.sign_in"))
                        .primary()
                        .xsmall()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_tool_login(tool, cx)),
                        ),
                );
            }
            ToolStatus::Missing | ToolStatus::Outdated { .. } => {
                if let Some(command) = self.install_command(tool) {
                    let command = if matches!(status, ToolStatus::Outdated { .. }) {
                        command.replacen("install", "upgrade", 1)
                    } else {
                        command
                    };
                    if self.brew_available() && matches!(status, ToolStatus::Missing) {
                        let (label, disabled): (SharedString, bool) =
                            match self.context.install.get(&tool) {
                                None => (t!("context.button.install_brew").into(), false),
                                Some(InstallPhase::Confirming) => (
                                    t!("context.button.confirm_install", command = command).into(),
                                    false,
                                ),
                                Some(InstallPhase::Running) => {
                                    (t!("context.button.installing").into(), true)
                                }
                            };
                        row = row.child(
                            Button::new(key("install"))
                                .label(label)
                                .primary()
                                .xsmall()
                                .disabled(disabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.install_tool(tool, window, cx)
                                })),
                        );
                    }
                    row = row.child(
                        Button::new(key("copy"))
                            .label(t!("context.button.copy_command"))
                            .ghost()
                            .xsmall()
                            .tooltip(command.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    command.clone(),
                                ));
                                this.status
                                    .set_info(t!("context.status.copied", command = command));
                                cx.notify();
                            })),
                    );
                }
                row = row.child(
                    Button::new(key("docs"))
                        .label(t!("context.button.docs"))
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| this.open_tool_docs(tool, cx))),
                );
            }
            ToolStatus::Ready { .. } => {}
        }
        row.into_any_element()
    }

    pub(super) fn render_bell_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let unread = self.context.notifications.unread_count(now_ms());
        let open = self.context.bell_open;
        div()
            .relative()
            .child(
                Button::new("bell-toggle")
                    .ghost()
                    .small()
                    .compact()
                    .size(px(28.))
                    .px_0()
                    .rounded(px(theme::RADIUS_MD))
                    .when(open, |b| b.bg(theme::sidebar_active()))
                    .tooltip(if unread > 0 {
                        t!("context.bell.tooltip_new")
                    } else {
                        t!("context.bell.title")
                    })
                    .child(icons::icon_sized(
                        icons::BELL,
                        15.0,
                        if unread > 0 {
                            theme::ink()
                        } else {
                            theme::ink_secondary()
                        },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_bell(cx))),
            )
            .when(unread > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(2.))
                        .min_w(px(14.))
                        .h(px(14.))
                        .px(px(3.))
                        .rounded_full()
                        .bg(theme::claude_warm())
                        .border_1()
                        .border_color(theme::canvas())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(9.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(gpui::white())
                        .child(if unread > 9 {
                            "9+".to_owned()
                        } else {
                            unread.to_string()
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_bell_panel(
        &self,
        right: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.context.bell_open {
            return None;
        }
        let now = now_ms();
        let items: Vec<notes_context::Notification> = self
            .context
            .notifications
            .visible(now)
            .into_iter()
            .cloned()
            .collect();
        let mut list: Vec<AnyElement> = Vec::new();
        for (i, n) in items.iter().enumerate() {
            let mut actions = div().flex().flex_wrap().gap_1();
            if let Some(tool) = n.kind.tool() {
                let status = self
                    .tool_info(tool)
                    .map(|t| t.status.clone())
                    .unwrap_or(ToolStatus::Missing);
                actions = actions.child(self.tool_fix_buttons(tool, &status, "bell", cx));
            }
            if let NotificationKind::StackOutOfOrder { note_id, .. }
            | NotificationKind::PrStateChanged { note_id, .. } = &n.kind
            {
                let note_id = note_id.clone();
                actions = actions.child(
                    Button::new(("notif-open", i))
                        .label(t!("context.button.open_note"))
                        .primary()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_notification_note(&note_id, window, cx);
                        })),
                );
            }
            let (id_later, id_mute, id_dismiss) = (n.id.clone(), n.id.clone(), n.id.clone());
            if n.kind.tool().is_some() {
                actions = actions
                    .child(
                        Button::new(("notif-later", i))
                            .label(t!("context.button.later"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.snooze_notification(&id_later, cx)
                            })),
                    )
                    .child(
                        Button::new(("notif-mute", i))
                            .label(t!("context.button.dont_suggest"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mute_notification(&id_mute, cx)
                            })),
                    );
            } else {
                actions = actions.child(
                    Button::new(("notif-dismiss", i))
                        .label(t!("context.button.dismiss"))
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismiss_notification(&id_dismiss, cx)
                        })),
                );
            }
            let (title, body) = super::context::notification_text(n);
            list.push(
                div()
                    .px_3()
                    .py_2p5()
                    .when(i > 0, |d| {
                        d.border_t_1().border_color(theme::border_subtle())
                    })
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .font_medium()
                                    .text_color(theme::ink())
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(theme::ink_subtle())
                                    .child(super::context::age_text(n.updated_at_ms, now)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::ink_muted())
                            .child(body),
                    )
                    .child(actions)
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("bell-panel")
                .absolute()
                .top(px(theme::TOP_BAR_HEIGHT - 6.))
                .right(px(right))
                .w(px(BELL_PANEL_WIDTH))
                .max_h(px(480.))
                .rounded(px(theme::RADIUS_LG))
                .bg(theme::surface_elevated())
                .border_1()
                .border_color(theme::border_card())
                .shadow(theme::shadow_popover())
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.context.bell_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme::border_subtle())
                        .text_xs()
                        .font_medium()
                        .text_color(theme::ink_muted())
                        .child(t!("context.bell.title")),
                )
                .child(
                    div()
                        .id("bell-panel-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .when(list.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_3()
                                    .py_6()
                                    .text_center()
                                    .text_size(px(12.5))
                                    .text_color(theme::ink_subtle())
                                    .child(t!("context.bell.caught_up")),
                            )
                        })
                        .children(list),
                )
                .into_any_element(),
        )
    }
}

fn tool_badge(
    id: impl Into<gpui::ElementId>,
    tool: ToolId,
    dot: Option<Hsla>,
    dimmed: bool,
) -> AnyElement {
    div()
        .id(id)
        .relative()
        .h(px(18.))
        .px(px(5.))
        .rounded(px(theme::RADIUS_SM))
        .border_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .text_size(px(10.5))
        .font_family(theme::FONT_MONO)
        .text_color(theme::ink_muted())
        .when(dimmed, |d| d.opacity(0.6))
        .child(tool.badge())
        .when_some(dot, |d, color| {
            d.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .right(px(-3.))
                    .size(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme::canvas())
                    .bg(color),
            )
        })
        .into_any_element()
}

fn tool_header(tool: ToolId, status: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(tool_badge(
            SharedString::from(format!("hdr-{tool}")),
            tool,
            None,
            false,
        ))
        .child(
            div()
                .text_size(px(12.5))
                .font_medium()
                .text_color(theme::ink())
                .child(tool.label()),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::ink_subtle())
                .child(status),
        )
}
