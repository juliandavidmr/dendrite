use super::*;
use gpui::{AnyElement, Focusable};
use gpui_component::{checkbox::Checkbox, input::Position};

pub(super) struct Heading {
    pub(super) row: usize,
    pub(super) level: usize,
    pub(super) title: String,
}

fn prose_rows(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut fence = None;
    source.lines().enumerate().filter(move |(_, line)| {
        let trimmed = line.trim_start();
        let marker = trimmed.as_bytes().first().copied().unwrap_or_default();
        let count = trimmed.bytes().take_while(|&byte| byte == marker).count();
        if let Some((open, length)) = fence {
            if marker == open && count >= length && trimmed[count..].trim().is_empty() {
                fence = None;
            }
            false
        } else if matches!(marker, b'`' | b'~') && count >= 3 && line.len() - trimmed.len() <= 3 {
            fence = Some((marker, count));
            false
        } else {
            true
        }
    })
}

pub(super) fn headings(source: &str) -> Vec<Heading> {
    prose_rows(source)
        .filter_map(|(row, line)| {
            let trimmed = line.trim_start_matches(' ');
            let level = trimmed.bytes().take_while(|&byte| byte == b'#').count();
            if line.len() - trimmed.len() > 3 || !(1..=6).contains(&level) {
                return None;
            }
            let body = trimmed[level..].strip_prefix([' ', '\t'])?.trim();
            let with_suffix_removed = body.trim_end_matches('#');
            let title = if with_suffix_removed.ends_with([' ', '\t']) {
                with_suffix_removed.trim_end()
            } else {
                body
            };
            (!title.is_empty()).then(|| Heading {
                row,
                level,
                title: title.into(),
            })
        })
        .collect()
}

fn list_enter(line: &str) -> Option<(usize, String)> {
    let text = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - text.len()];
    let (marker, rest) = text.split_once(' ')?;
    let next = if matches!(marker, "-" | "*" | "+") {
        marker.to_owned()
    } else {
        let end = marker.as_bytes().last().copied()?;
        let digits = marker.strip_suffix(['.', ')'])?;
        format!(
            "{}{}",
            digits.parse::<u32>().ok()?.checked_add(1)?,
            char::from(end)
        )
    };
    let (task, content) = ["[ ]", "[x]", "[X]"]
        .into_iter()
        .find_map(|marker| {
            (rest == marker)
                .then_some("")
                .or_else(|| rest.strip_prefix(marker)?.strip_prefix(' '))
        })
        .map_or(("", rest), |content| ("[ ] ", content));
    if content.trim().is_empty() {
        Some((line.len(), String::new()))
    } else {
        Some((0, format!("\n{indent}{next} {task}")))
    }
}

#[derive(Clone, Copy)]
enum Format {
    Bold,
    Link,
    Heading,
    Checklist,
}

impl Format {
    fn replacement(self, text: &str) -> (String, usize) {
        let replacement = match self {
            Self::Bold => text
                .strip_prefix("**")
                .and_then(|inner| inner.strip_suffix("**"))
                .map_or_else(|| format!("**{text}**"), str::to_owned),
            Self::Link => format!(
                "[{}]()",
                text.replace('\\', "\\\\")
                    .replace('[', "\\[")
                    .replace(']', "\\]")
            ),
            Self::Heading | Self::Checklist => {
                let prefix = if matches!(self, Self::Heading) {
                    "## "
                } else {
                    "- [ ] "
                };
                text.split('\n')
                    .map(|line| {
                        if line.trim().is_empty() {
                            line.to_owned()
                        } else {
                            format!("{prefix}{line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        let cursor = replacement.len() - usize::from(matches!(self, Self::Link));
        (replacement, cursor)
    }
}

fn split_row(anchor: usize, row: usize) -> (usize, usize) {
    if row <= anchor {
        (0, row)
    } else {
        (2, row - anchor - 1)
    }
}

impl Editor {
    pub(super) fn jump_to_note_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (target, local, segment) = if let Some(split) = &self.split_canvas {
            let (segment, local) = split_row(split.anchor_line, row);
            (
                if segment == 0 {
                    split.top.clone()
                } else {
                    split.bottom.clone()
                },
                local,
                Some(segment),
            )
        } else {
            (self.input.clone(), row, None)
        };
        target.update(cx, |input, cx| {
            if local > input.text().offset_to_point(input.text().len()).row {
                return;
            }
            input.set_cursor_position(Position::new(local as u32, 0), window, cx);
        });
        if let Some(segment) = segment {
            let scroll = self.writing_scroll.clone();
            window.on_next_frame(move |window, cx| {
                let Some(child) = scroll.bounds_for_item(segment) else {
                    return;
                };
                let y = target
                    .update(cx, |input, cx| {
                        let byte = input.text().line_start_offset(local);
                        let anchor = input.text().offset_to_offset_utf16(byte);
                        let first = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                        let target = input.bounds_for_range(
                            anchor..anchor,
                            Bounds::default(),
                            window,
                            cx,
                        )?;
                        Some(target.origin.y - first.origin.y)
                    })
                    .unwrap_or(px(0.));
                let view = scroll.bounds();
                let offset =
                    (view.top() - child.top() - y).clamp(-scroll.max_offset().height, px(0.));
                scroll.set_offset(point(px(0.), offset));
                window.refresh();
            });
        }
        self.selection = None;
        self.inspected_annotation = None;
        self.exact_number = None;
        self.annotations_dirty = true;
        cx.notify();
    }

    pub(super) fn note_outline(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ensure_doc_cache();
        let headings = &self.doc_cache.as_ref()?.headings;
        if headings.is_empty() {
            return None;
        }
        let open = self.outline_open;
        Some(
            div()
                .mx_4()
                .mb_1()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    Button::new("toggle-note-outline")
                        .label(if open { "Hide outline" } else { "Show outline" })
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.outline_open = !this.outline_open;
                            cx.notify();
                        })),
                )
                .when(open, |body| {
                    body.child(
                        div()
                            .id("note-outline")
                            .w_full()
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(headings.iter().map(|heading| {
                                let row = heading.row;
                                div().pl(px(8. + 12. * (heading.level - 1) as f32)).child(
                                    Button::new(("outline-row", row))
                                        .label(heading.title.clone())
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.jump_to_note_row(row, window, cx)
                                        })),
                                )
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn continue_list(
        &mut self,
        target: &InputEntity,
        row_offset: usize,
        event: &gpui_component::input::Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.secondary || self.links.is_some() {
            return;
        }
        let Some(note) = &self.state.note else { return };
        let input = target.read(cx);
        let rope = input.text();
        let byte = input.cursor();
        let row = rope.offset_to_point(byte).row;
        let start = rope.line_start_offset(row);
        let Some((_, full_line)) = prose_rows(&note.markdown).find(|(r, _)| *r == row + row_offset)
        else {
            return;
        };
        if byte - start != full_line.len() || rope.slice(start..byte) != full_line {
            return;
        }
        let Some((remove, replacement)) = list_enter(full_line) else {
            return;
        };
        let range = rope.offset_to_offset_utf16(byte - remove)..rope.offset_to_offset_utf16(byte);
        target.update(cx, |input, cx| {
            if input
                .selected_text_range(false, window, cx)
                .is_some_and(|s| !s.range.is_empty())
            {
                return;
            }
            input.replace_text_in_range(Some(range), &replacement, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        });
        if window.default_prevented() {
            cx.stop_propagation();
        }
    }

    pub(super) fn selection_tools(
        &self,
        target: &InputEntity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.links.is_some() || !target.read(cx).focus_handle(cx).is_focused(window) {
            return None;
        }
        let (range, multiline) = target.update(cx, |input, cx| {
            let selection = input.selected_text_range(false, window, cx)?.range;
            let text = input.text_for_range(selection.clone(), &mut None, window, cx)?;
            (!text.trim().is_empty()).then(|| (selection, text.contains('\n')))
        })?;
        let mut row = div()
            .px(px(EDITOR_PAD_X))
            .pb_1()
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (id, label, action) in [
            ("format-bold", "Bold", Format::Bold),
            ("format-link", "Link", Format::Link),
            ("format-heading", "Heading", Format::Heading),
            ("format-checklist", "Checklist", Format::Checklist),
        ] {
            if id == "format-link" && multiline {
                continue;
            }
            if id == "format-heading" {
                row = row.child(
                    div()
                        .text_xs()
                        .px_1()
                        .text_color(theme::ink_muted())
                        .child("Convert to"),
                );
            }
            let target = target.clone();
            let range = range.clone();
            row = row.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        target.update(cx, |input, cx| {
                            if input
                                .selected_text_range(false, window, cx)
                                .map(|s| s.range)
                                != Some(range.clone())
                            {
                                return;
                            }
                            let rope = input.text();
                            let mut edit_range = range.clone();
                            let mut start = rope.offset_utf16_to_offset(range.start);
                            if matches!(action, Format::Heading | Format::Checklist) {
                                let end = rope.offset_utf16_to_offset(range.end);
                                let start_row = rope.offset_to_point(start).row;
                                let end_row = rope.offset_to_point(end.saturating_sub(1)).row;
                                start = rope.line_start_offset(start_row);
                                let next = rope.line_start_offset(end_row + 1);
                                let line = rope.slice(start..next).to_string();
                                let end = start + line.trim_end_matches(['\r', '\n']).len();
                                edit_range = rope.offset_to_offset_utf16(start)
                                    ..rope.offset_to_offset_utf16(end);
                            }
                            let Some(text) =
                                input.text_for_range(edit_range.clone(), &mut None, window, cx)
                            else {
                                return;
                            };
                            let (replacement, cursor) = action.replacement(&text);
                            input.replace_text_in_range(Some(edit_range), &replacement, window, cx);
                            let position = input.text().offset_to_position(start + cursor);
                            input.set_cursor_position(position, window, cx);
                        });
                        cx.notify();
                        this.annotations_dirty = true;
                    })),
            );
        }
        Some(row.into_any_element())
    }

    pub(super) fn writing_marks(
        &mut self,
        target: &InputEntity,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_doc_cache();
        let rows = self
            .doc_cache
            .as_ref()
            .into_iter()
            .flat_map(|cache| &cache.headings)
            .map(|heading| (heading.row, heading.level))
            .collect::<Vec<_>>();
        let checks = self
            .live_model()
            .map(|model| model.0.checklist_items.clone())
            .unwrap_or_default();
        let diffs = self.what_if_diffs();
        let (headings, checks) = target.update(cx, |input, cx| {
            let rope = input.text();
            let count = rope.offset_to_point(rope.len()).row + 1;
            let in_segment = |row: usize| (offset..offset + count).contains(&row);
            let origin = input.bounds_for_range(0..0, Bounds::default(), window, cx);
            let mut at = |row: usize, column: usize| {
                let utf16 = input
                    .text()
                    .offset_to_offset_utf16(input.text().line_start_offset(row - offset) + column);
                let b = input.bounds_for_range(utf16..utf16 + 1, Bounds::default(), window, cx)?;
                let y = b.origin.y - origin?.origin.y;
                (y >= px(0.) && b.size.width > px(0.))
                    .then_some((px(EDITOR_PAD_X) + b.origin.x, px(EDITOR_PAD_Y) + y))
            };
            let headings = rows
                .into_iter()
                .filter(|(r, _)| in_segment(*r))
                .filter_map(|(r, level)| Some((at(r, 0)?.1, level)))
                .collect::<Vec<_>>();
            let checks = checks
                .into_iter()
                .filter(|c| in_segment(c.line))
                .filter_map(|c| {
                    let source = self
                        .state
                        .note
                        .as_ref()?
                        .markdown
                        .get(..c.marker_range.start)?;
                    let column = source.len() - source.rfind('\n').map_or(0, |i| i + 1);
                    let xy = at(c.line, column.checked_sub(1)?)?;
                    Some((xy, c))
                })
                .collect::<Vec<_>>();
            (headings, checks)
        });
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(headings.into_iter().map(|(top, level)| {
                div()
                    .absolute()
                    .left(px(4.))
                    .top(top)
                    .text_xs()
                    .font_semibold()
                    .text_color(if level == 1 {
                        theme::ink()
                    } else {
                        theme::ink_secondary()
                    })
                    .child(format!("H{level}"))
            }))
            .children(checks.into_iter().map(|((left, top), item)| {
                let checked = diffs
                    .iter()
                    .find(|d| d.line == item.line && d.old_token.starts_with('['))
                    .map_or(item.checked, |d| d.new_token.eq_ignore_ascii_case("[x]"));
                div()
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(px(17.))
                    .h(px(20.))
                    .bg(theme::canvas())
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Checkbox::new(("writing-check", item.index))
                            .checked(checked)
                            .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                                this.toggle_checklist_item(item.index, *checked, window, cx);
                            })),
                    )
            }))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_keeps_document_rows_across_an_embedded_view() {
        assert_eq!(split_row(5, 2), (0, 2));
        assert_eq!(split_row(5, 5), (0, 5));
        assert_eq!(split_row(5, 6), (2, 0));
        assert_eq!(split_row(5, 14), (2, 8));
    }

    #[test]
    fn enter_continues_lists_and_exits_empty_items() {
        assert_eq!(list_enter("  - [x] Mix"), Some((0, "\n  - [ ] ".into())));
        assert_eq!(list_enter("3. Bake"), Some((0, "\n4. ".into())));
        assert_eq!(list_enter("  * "), Some((4, String::new())));
        assert_eq!(list_enter("Write - then bake"), None);
    }

    #[test]
    fn selection_actions_keep_markdown_and_unicode() {
        assert_eq!(
            Format::Bold.replacement("Crème 🥖"),
            ("**Crème 🥖**".into(), 15)
        );
        assert_eq!(Format::Link.replacement("Recipe"), ("[Recipe]()".into(), 9));
        assert_eq!(
            Format::Checklist.replacement("Bake\nCool").0,
            "- [ ] Bake\n- [ ] Cool"
        );
    }

    #[test]
    fn heading_levels_ignore_fenced_examples() {
        let headings = headings("# Recipe\r\n~~~md\n## Not a heading\n~~~\n## Steps ###\n");
        assert_eq!(
            headings
                .iter()
                .map(|h| (h.row, h.level, h.title.as_str()))
                .collect::<Vec<_>>(),
            vec![(0, 1, "Recipe"), (4, 2, "Steps")]
        );
    }
}
