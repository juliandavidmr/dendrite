//! Marks the blocks a Live lens suggestion was derived from: a rail and a faint tint over its
//! origin while the lens is hovered in the strip, and a tag on a hovered origin block that
//! leads back to its lenses. Nothing is drawn at rest, so long notes read undisturbed.

use std::rc::Rc;

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use notes_domain::{MarkdownProjection, Suggestion};

use super::{Editor, icons, theme};

/// Left edge of a block's text inside its row: the gutter holds the add and drag buttons.
const TEXT_INSET: f32 = 44.0;
/// The rail and tint start just left of the text so they frame it without touching it.
const MARK_INSET: f32 = TEXT_INSET - 4.0;
/// How far the tag rises above its block: its whole height bar a sliver that overlaps the
/// block, so the pointer crosses from the block into the tag without a gap.
const TAG_LIFT: f32 = 20.0;

/// A lens in the strip with the palette tone of its origin marks; `tone` is `None` when the
/// lens reads the note as a whole and has nothing to mark.
#[derive(Clone)]
pub(super) struct StripLens {
    pub suggestion: Rc<Suggestion>,
    pub tone: Option<usize>,
}

/// One lens covering a block, and whether the block opens or closes the lens's run of
/// consecutive origin blocks (the tint rounds its corners there).
#[derive(Clone)]
pub(super) struct LensMark {
    pub suggestion: Rc<Suggestion>,
    pub tone: usize,
    pub top: bool,
    pub bottom: bool,
}

/// Gives each lens with an origin a tone, in strip order, wrapping around the palette.
pub(super) fn strip_lenses(suggestions: Vec<Suggestion>) -> Vec<StripLens> {
    let mut next_tone = 0;
    suggestions
        .into_iter()
        .map(|suggestion| {
            let tone = (!suggestion.origin_lines.is_empty()).then(|| {
                next_tone += 1;
                (next_tone - 1) % theme::LENS_TONE_COUNT
            });
            StripLens {
                suggestion: Rc::new(suggestion),
                tone,
            }
        })
        .collect()
}

/// The lens marks of every block, indexed like the document's blocks.
pub(super) fn plan_lens_marks(
    projection: &MarkdownProjection,
    lenses: &[StripLens],
    block_count: usize,
) -> Vec<Vec<LensMark>> {
    let mut marks = vec![Vec::new(); block_count];
    if lenses.iter().all(|lens| lens.tone.is_none()) {
        return marks;
    }
    let mut ordered: Vec<_> = projection.spans.iter().collect();
    ordered.sort_by_key(|span| span.lines.start);
    for lens in lenses {
        let Some(tone) = lens.tone else { continue };
        let mut blocks: Vec<usize> = lens
            .suggestion
            .origin_lines
            .iter()
            .filter_map(|&line| {
                let at = ordered.partition_point(|span| span.lines.start <= line);
                let span = ordered.get(at.checked_sub(1)?)?;
                span.lines.contains(&line).then_some(span.block_index)
            })
            .filter(|&index| index < block_count)
            .collect();
        blocks.sort_unstable();
        blocks.dedup();
        for (i, &index) in blocks.iter().enumerate() {
            let top = i == 0 || blocks[i - 1] + 1 != index;
            let bottom = blocks.get(i + 1).is_none_or(|&next| next != index + 1);
            marks[index].push(LensMark {
                suggestion: lens.suggestion.clone(),
                tone,
                top,
                bottom,
            });
        }
    }
    marks
}

impl Editor {
    /// Highlights a lens's origin from the strip and brings its first block into view.
    pub(super) fn hover_strip_lens(&mut self, lens: &StripLens, hovered: bool) {
        let id = &lens.suggestion.id;
        if hovered {
            self.hovered_lens = Some(id.clone());
            if let Some(index) = self
                .lens_marks
                .iter()
                .position(|marks| marks.iter().any(|mark| &mark.suggestion.id == id))
            {
                // Jump straight to the block: `scroll_to_reveal_item` measures the distance
                // with the heights of rows rendered so far and falls short in long notes.
                let list = &self.blocks.list;
                let viewport = list.viewport_bounds();
                let visible = list.bounds_for_item(index).is_some_and(|bounds| {
                    bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom()
                });
                if !visible {
                    list.scroll_to(gpui::ListOffset {
                        item_ix: index,
                        offset_in_item: px(0.),
                    });
                }
            }
        } else if self.hovered_lens.as_ref() == Some(id) {
            self.hovered_lens = None;
        }
    }

    /// Wraps a block row with its lens marks: tint and rail while one of its lenses is
    /// hovered, a neutral rail while the strip or the row is hovered, and the row's tag.
    pub(super) fn decorate_lens_row(
        &mut self,
        index: usize,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(marks) = self.lens_marks.get(index).filter(|marks| !marks.is_empty()) else {
            return row;
        };
        let marks = marks.clone();
        let highlighted = self
            .hovered_lens
            .as_ref()
            .and_then(|id| marks.iter().find(|mark| &mark.suggestion.id == id));
        let row_hovered = self.hovered_lens_row == Some(index);
        // Hovering an origin block outlines the whole origin of its lenses, not just itself.
        let shared = self
            .hovered_lens_row
            .and_then(|row| self.lens_marks.get(row))
            .and_then(|hovered| {
                marks.iter().find(|mark| {
                    hovered
                        .iter()
                        .any(|other| other.suggestion.id == mark.suggestion.id)
                })
            });
        let rail_mark = highlighted.or(shared).unwrap_or(&marks[0]).clone();
        let rail = match highlighted {
            Some(mark) => Some(theme::lens_tone(mark.tone)),
            None if shared.is_some() || self.lens_strip_hovered => Some(theme::ink_subtle()),
            None => None,
        };
        let highlighted = highlighted.cloned();
        let radius = px(theme::RADIUS_SM);
        div()
            .id(("lens-row", index))
            .relative()
            .w_full()
            .min_w_0()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let next = if *hovered {
                    Some(index)
                } else if this.lens_tag_hovered {
                    // Moving onto the tag above the block: hover listeners bubble child
                    // first, so the tag has already claimed the pointer. Keep it open.
                    this.hovered_lens_row
                } else {
                    this.hovered_lens_row.filter(|row| *row != index)
                };
                if this.hovered_lens_row != next {
                    this.hovered_lens_row = next;
                    cx.notify();
                }
            }))
            .when_some(highlighted.clone(), |wrap, mark| {
                wrap.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(MARK_INSET))
                        .right(px(-6.))
                        .when(mark.top, |tint| tint.rounded_tr(radius))
                        .when(mark.bottom, |tint| tint.rounded_br(radius))
                        .bg(theme::lens_tint(mark.tone)),
                )
            })
            .child(row)
            .when_some(rail, |wrap, color| {
                let mark = &rail_mark;
                wrap.child(
                    div()
                        .absolute()
                        .top(px(if mark.top { 3. } else { 0. }))
                        .bottom(px(if mark.bottom { 3. } else { 0. }))
                        .left(px(MARK_INSET))
                        .w(px(2.))
                        .when(mark.top, |rail| rail.rounded_t(px(1.)))
                        .when(mark.bottom, |rail| rail.rounded_b(px(1.)))
                        .bg(color)
                        .opacity(if highlighted.is_some() { 1.0 } else { 0.6 }),
                )
            })
            .when(row_hovered, |wrap| {
                wrap.child(self.render_lens_tag(index, &marks, cx))
            })
            .into_any_element()
    }

    /// The hovered origin block's lenses, each a small chip that highlights its origin and
    /// opens it on click.
    fn render_lens_tag(
        &mut self,
        index: usize,
        marks: &[LensMark],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip = theme::chip_button(false, cx);
        div()
            .id(("lens-tag", index))
            .absolute()
            .top(px(-TAG_LIFT))
            .right_0()
            // The tag overlaps the row above; without blocking, that row still counts as
            // hovered under it and shows its add/drag controls. Wheel scrolling passes through.
            .block_mouse_except_scroll()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.lens_tag_hovered = *hovered;
                if *hovered {
                    this.hovered_lens_row = Some(index);
                } else if this.hovered_lens_row == Some(index) {
                    // Leaving the tag: back onto the block re-enters its row (handled after
                    // this listener), anywhere else closes the tag.
                    this.hovered_lens_row = None;
                }
                cx.notify();
            }))
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .py_0p5()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(theme::border_subtle())
            .bg(theme::surface_subtle())
            .shadow(theme::shadow_chip())
            .child(icons::icon_sized(
                icons::SPARKLES,
                11.,
                theme::claude_warm(),
            ))
            .children(marks.iter().enumerate().map(|(slot, mark)| {
                let suggestion = mark.suggestion.clone();
                let hovered_id = suggestion.id.clone();
                Button::new(SharedString::from(format!("lens-tag-{index}-{slot}")))
                    .custom(chip)
                    .xsmall()
                    .cursor_pointer()
                    .rounded(px(theme::RADIUS_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(theme::lens_tone(mark.tone)),
                            )
                            .child(mark.suggestion.label.clone()),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.hovered_lens = Some(hovered_id.clone());
                        } else if this.hovered_lens.as_ref() == Some(&hovered_id) {
                            this.hovered_lens = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_suggestion(&suggestion);
                        cx.notify();
                    }))
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// Opens a suggested lens as the note's view.
    pub(super) fn install_suggestion(&mut self, suggestion: &Suggestion) {
        self.cancel_job();
        self.hovered_lens = None;
        self.hovered_lens_row = None;
        self.lens_tag_hovered = false;
        self.lens_strip_hovered = false;
        if super::report(
            &mut self.status,
            self.state.install(suggestion.view.clone()),
            "",
        )
        .is_some()
        {
            self.activate_view_ui();
        }
    }
}

#[cfg(test)]
mod tests {
    use notes_domain::{BlockDocument, NoteId};

    use super::*;

    fn suggestion(id: &str, origin_lines: Vec<usize>) -> Suggestion {
        let mut suggestion = notes_eval::detect_suggestion_opportunities(
            NoteId::from_u128(1),
            "- [ ] a\n- [ ] b\n- [ ] c\n",
            None,
        )
        .remove(0);
        suggestion.id = id.into();
        suggestion.origin_lines = origin_lines;
        suggestion
    }

    #[test]
    fn lenses_mark_their_origin_blocks_as_runs() {
        let doc =
            BlockDocument::from_markdown("# Meds\n\n- [ ] a\n- [ ] b\n\nfree text\n\n- [ ] c\n");
        let projection = doc.to_markdown_with_map();
        let line = |text: &str| {
            projection
                .markdown
                .lines()
                .position(|line| line.contains(text))
                .unwrap()
        };
        let lenses = strip_lenses(vec![
            suggestion("checklist", vec![line("a"), line("b"), line("c")]),
            suggestion("whole-note", vec![]),
            suggestion("pair", vec![line("b"), line("c")]),
        ]);
        assert_eq!(
            lenses.iter().map(|lens| lens.tone).collect::<Vec<_>>(),
            [Some(0), None, Some(1)]
        );

        let marks = plan_lens_marks(&projection, &lenses, doc.blocks.len());
        let block = |text: &str| projection.block_for_line(line(text)).unwrap();
        let index = |text: &str| doc.index_of(block(text)).unwrap();
        let summary = |text: &str| {
            marks[index(text)]
                .iter()
                .map(|mark| (mark.suggestion.id.as_str(), mark.top, mark.bottom))
                .collect::<Vec<_>>()
        };
        assert_eq!(summary("Meds"), []);
        assert_eq!(summary("a"), [("checklist", true, false)]);
        assert_eq!(
            summary("b"),
            [("checklist", false, true), ("pair", true, true)]
        );
        assert_eq!(summary("free text"), []);
        assert_eq!(
            summary("c"),
            [("checklist", true, true), ("pair", true, true)]
        );
    }
}
