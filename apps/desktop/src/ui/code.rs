use gpui::{Context, SharedString, div, prelude::*, px};
use gpui_component::{
    Sizable, StyledExt,
    button::{Button, ButtonVariants},
};
use notes_runner::{CodeLanguage, ExecutionTrigger};

use super::{Editor, theme};

impl Editor {
    pub(super) fn code_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let blocks = self.state.code_blocks();
        if blocks.is_empty() {
            return None;
        }
        let subtle = theme::subtle_button(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(blocks.into_iter().map(move |block| {
                    let id = block.id;
                    let language = match block.language {
                        CodeLanguage::JavaScript => "JavaScript",
                        CodeLanguage::Bash => "Bash (not sandboxed)",
                    };
                    let revision = self
                        .state
                        .note
                        .as_ref()
                        .map(|note| (note.id, note.sync.revision));
                    let result = self.code_output.get(&id);
                    div()
                        .bg(theme::paper_2())
                        .border_1()
                        .border_color(theme::rule())
                        .rounded(px(theme::RADIUS_MD))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_medium()
                                                .text_color(theme::ink())
                                                .child(language),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::muted())
                                                .child(format!("Line {}", block.line + 1)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when_some(result, |bar, (open, _)| {
                                            bar.child(
                                                Button::new(("toggle-output", id))
                                                    .label(if *open {
                                                        "Hide output"
                                                    } else {
                                                        "Show output"
                                                    })
                                                    .ghost()
                                                    .small()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some((open, _)) =
                                                            this.code_output.get_mut(&id)
                                                        {
                                                            *open = !*open;
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new(("run-block", id))
                                                .label("Run")
                                                .custom(subtle)
                                                .small()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.flush_editor(cx)
                                                        || this
                                                            .state
                                                            .note
                                                            .as_ref()
                                                            .map(|note| {
                                                                (note.id, note.sync.revision)
                                                            })
                                                            != revision
                                                    {
                                                        return;
                                                    }
                                                    let text = match this.state.run_block(
                                                        &block,
                                                        ExecutionTrigger::ManualUserClick,
                                                    ) {
                                                        Ok(out) => format!(
                                                            "Exit status: {}{}{}\n\nstdout\n{}\n\nstderr\n{}",
                                                            out.exit_code.map_or_else(
                                                                || "none".into(),
                                                                |code| code.to_string()
                                                            ),
                                                            if out.timed_out {
                                                                ", timed out"
                                                            } else {
                                                                ""
                                                            },
                                                            if out.truncated {
                                                                ", truncated"
                                                            } else {
                                                                ""
                                                            },
                                                            out.stdout,
                                                            out.stderr
                                                        ),
                                                        Err(error) => error.to_string(),
                                                    };
                                                    this.code_output
                                                        .insert(id, (true, text.into()));
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .when_some(result.filter(|(open, _)| *open), |row, (_, output)| {
                            row.child(
                                div()
                                    .id(("code-output", id))
                                    .max_h(px(180.))
                                    .overflow_y_scroll()
                                    .bg(theme::paper())
                                    .border_1()
                                    .border_color(theme::rule())
                                    .rounded(px(theme::RADIUS_SM))
                                    .p_2()
                                    .text_xs()
                                    .text_color(theme::ink_2())
                                    .font_family(SharedString::from("monospace"))
                                    .child(output.clone()),
                            )
                        })
                })),
        )
    }
}
