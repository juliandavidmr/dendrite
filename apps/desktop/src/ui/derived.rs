use std::collections::HashMap;

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IndexPath, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    chart::{BarChart, LineChart, PieChart},
    checkbox::Checkbox,
    input::{Input, InputEvent},
    radio::{Radio, RadioGroup},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    slider::{Slider, SliderEvent, SliderState},
};
use notes_domain::{ButtonAction, ChartKind, ControlValue, LayoutDirection};
use notes_eval::{ControlInput, EvaluatedView};

use super::{Editor, InputEntity, Job, field, icons, inline, live, report, theme};
use crate::app_state::scalar;

type Dropdown = SelectState<SearchableVec<SharedString>>;

#[derive(Default)]
pub(super) struct Controls {
    selects: HashMap<String, (Entity<Dropdown>, Subscription)>,
    text: HashMap<String, (InputEntity, Subscription)>,
    sliders: HashMap<String, (Entity<SliderState>, Subscription)>,
}

impl Controls {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Editor {
    pub(super) fn derived(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_view = self.state.view.is_some();
        let scenario = self.is_scenario();
        let scenario_summary = self.scenario_summary();
        let view_source = self.view_source_button(cx);
        let placement = self.effective_lens_mode();
        let docked_view = if placement == Some(inline::LensMode::Drawer) {
            Some(self.live_evaluated())
        } else {
            None
        };
        let docked_content = docked_view.map(|evaluated| match evaluated {
            Ok(view) => self.primitive(view, "root", window, cx),
            Err(error) => {
                self.controls.clear();
                div()
                    .text_xs()
                    .text_color(theme::danger())
                    .child(format!("Cannot evaluate view: {error}"))
                    .into_any_element()
            }
        });
        let header_title = self
            .state
            .view
            .as_ref()
            .map(|spec| spec.label.clone())
            .unwrap_or_else(|| "Ask Dendrite".to_owned());
        let pinned = self.state.view.as_ref().is_some_and(|spec| spec.pinned);
        let active_view_id = self.state.view.as_ref().map(|spec| spec.id);
        let drifted = has_view && self.cached_drifted();
        let busy = self.busy;
        let subtle = theme::subtle_button(cx);
        let active_chip = theme::chip_button(true, cx);
        let neutral_chip = theme::chip_button(false, cx);
        let suggestions = self.collected_suggestions();
        let has_pills = !self.state.pinned.is_empty() || !suggestions.is_empty();
        let choice = self
            .choice
            .as_ref()
            .map(|c| (c.mention.clone(), c.options.clone()));

        div()
            .id("derived")
            .w(px(theme::DRAWER_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme::sidebar_bg_solid())
            .border_l_1()
            .border_color(theme::border_sidebar())
            .flex()
            .flex_col()
            // Panel header
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme::border_subtle())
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
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(SharedString::from(theme::FONT_SERIF))
                                    .text_size(px(19.))
                                    .text_color(theme::ink())
                                    .child(header_title),
                            )
                            .when(busy, |header| {
                                header.child(
                                    div()
                                        .bg(theme::tint_warm())
                                        .text_color(theme::claude_warm())
                                        .rounded(px(theme::RADIUS_PILL))
                                        .px_2()
                                        .py_0p5()
                                        .text_xs()
                                        .font_medium()
                                        .child("Updating view…"),
                                )
                            })
                            .when(!busy && drifted, |header| {
                                header.child(
                                    div()
                                        .bg(theme::tint_danger())
                                        .text_color(theme::danger())
                                        .rounded(px(theme::RADIUS_PILL))
                                        .px_2()
                                        .py_0p5()
                                        .text_xs()
                                        .font_medium()
                                        .child("Structure changed"),
                                )
                            })
                            .child(
                                Button::new("close-views-panel")
                                    .label("Close")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.views_panel = false;
                                        this.annotations_dirty = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(has_view, |header| {
                        header.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("pin")
                                        .label(if pinned { "Unpin" } else { "Pin" })
                                        .custom(theme::chip_button(pinned, cx))
                                        .rounded(px(theme::RADIUS_MD))
                                        .xsmall()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_job();
                                            if this.flush_editor(cx) {
                                                report(
                                                    &mut this.status,
                                                    this.state.pin(!pinned),
                                                    "",
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("recompile")
                                        .label("Recompile")
                                        .disabled(scenario)
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.revise(None, false, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("apply")
                                        .label("Apply")
                                        .disabled(scenario)
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.apply_view(window, cx)
                                        })),
                                )
                                .when(placement != Some(inline::LensMode::Embedded), |row| {
                                    row.child(
                                        Button::new("drawer-embed-view")
                                            .label("Embed")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_lens_mode(inline::LensMode::Embedded);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(placement != Some(inline::LensMode::Floating), |row| {
                                    row.child(
                                        Button::new("drawer-float-view")
                                            .label("Float")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_lens_mode(inline::LensMode::Floating);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(placement != Some(inline::LensMode::Collapsed), |row| {
                                    row.child(
                                        Button::new("drawer-collapse-view")
                                            .label("Collapse")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_lens_mode(inline::LensMode::Collapsed);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(placement != Some(inline::LensMode::Drawer), |row| {
                                    row.child(
                                        Button::new("drawer-dock-view")
                                            .label("Dock")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_lens_mode(inline::LensMode::Drawer);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("dismiss")
                                        .label("Clear view")
                                        .disabled(scenario)
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_job();
                                            this.inspecting = false;
                                            this.controls.clear();
                                            this.discard_live_changes();
                                            this.lens_mode = None;
                                            this.split_canvas = None;
                                            report(&mut this.status, this.state.dismiss(), "");
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            // Scrollable body: disambiguation, refine, inspector, and suggestions.
            .child(
                div()
                    .id("derived-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when_some(docked_content, |body, content| {
                        body.child(
                            div()
                                .id("docked-live-view")
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_xs()
                                                .text_color(if scenario {
                                                    theme::claude_warm()
                                                } else {
                                                    theme::ink_muted()
                                                })
                                                .child(if scenario {
                                                    "What if preview"
                                                } else {
                                                    "Live"
                                                }),
                                        )
                                        .when_some(view_source, |row, button| row.child(button))
                                        .when(scenario, |row| {
                                            row.child(
                                                Button::new("docked-commit-preview")
                                                    .label("Apply")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.commit_scenario(window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("docked-discard-preview")
                                                    .label("Discard")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.discard_scenario(window, cx);
                                                        },
                                                    )),
                                            )
                                        })
                                        .when(!scenario, |row| {
                                            row.child(
                                                Button::new("docked-start-preview")
                                                    .label("What if")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.toggle_scenario(window, cx);
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                                .when_some(scenario_summary, |view, summary| view.child(summary))
                                .child(content),
                        )
                    })
                    .when_some(choice, |body, (mention, options)| {
                        body.child(
                            div()
                                .bg(theme::surface_elevated())
                                .border_1()
                                .border_color(theme::border_card())
                                .rounded(px(theme::RADIUS_LG))
                                .shadow(theme::shadow_card())
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(theme::ink())
                                        .child(format!("Which note is “{mention}”?")),
                                )
                                .child(div().flex().flex_col().gap_1().children(
                                    options.into_iter().map(|(id, title)| {
                                        let short_id = id.0.to_string()[..8].to_owned();
                                        div()
                                            .id(SharedString::from(format!("choose-{}", id.0)))
                                            .cursor_pointer()
                                            .rounded(px(theme::RADIUS_SM))
                                            .px_2()
                                            .py_1p5()
                                            .hover(|style| style.bg(theme::sidebar_hover()))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(choice) = this.choice.take() {
                                                    let candidates = choice
                                                        .candidates
                                                        .into_iter()
                                                        .filter(|(candidate, _)| {
                                                            *candidate == id
                                                                || !choice
                                                                    .options
                                                                    .iter()
                                                                    .any(|(other, _)| {
                                                                        other == candidate
                                                                    })
                                                        })
                                                        .collect();
                                                    this.run(
                                                        Job::Compile {
                                                            intent: choice.intent,
                                                            selection: choice.selection,
                                                            candidates,
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme::ink())
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(SharedString::from(
                                                        theme::FONT_MONO,
                                                    ))
                                                    .text_color(theme::ink_muted())
                                                    .child(short_id),
                                            )
                                    }),
                                )),
                        )
                    })
                    .when(has_view, |body| {
                        body.child(
                                div()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(theme::border_subtle())
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .bg(theme::surface_elevated())
                                            .border_1()
                                            .border_color(theme::border_card())
                                            .rounded(px(theme::RADIUS_LG))
                                            .shadow(theme::shadow_chip())
                                            .pl_2p5()
                                            .pr_1p5()
                                            .py_1()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        Input::new(&self.refine)
                                                            .disabled(scenario)
                                                            .appearance(false)
                                                            .small(),
                                                    ),
                                            )
                                            .child(
                                                Button::new("refine")
                                                    .disabled(scenario)
                                                    .label("Refine")
                                                    .primary()
                                                    .small()
                                                    .rounded(px(theme::RADIUS_MD))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.refine(window, cx)
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div().flex().items_center().child(
                                            Button::new("inspect")
                                                .label(if self.inspecting {
                                                    "Hide View Spec"
                                                } else {
                                                    "Inspect View Spec"
                                                })
                                                .ghost()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.inspecting = !this.inspecting;
                                                    if this.inspecting
                                                        && let Some(view) = &this.state.view
                                                    {
                                                        match serde_json::to_string_pretty(view) {
                                                            Ok(json) => {
                                                                this.inspector.update(
                                                                    cx,
                                                                    |input, cx| {
                                                                        input.set_value(
                                                                            json, window, cx,
                                                                        )
                                                                    },
                                                                )
                                                            }
                                                            Err(error) => {
                                                                this.status =
                                                                    error.to_string().into()
                                                            }
                                                        }
                                                    }
                                                    cx.notify();
                                                })),
                                        ),
                                    )
                                    .when(self.inspecting, |footer| {
                                        footer.child(
                                            div()
                                                .bg(theme::canvas())
                                                .border_1()
                                                .border_color(theme::border_subtle())
                                                .rounded(px(theme::RADIUS_LG))
                                                .shadow(theme::shadow_chip())
                                                .p_2p5()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(Input::new(&self.inspector).appearance(false))
                                                .child(
                                                    div().flex().justify_end().child(
                                                        Button::new("apply-spec")
                                                            .disabled(scenario)
                                                            .label("Apply View Spec")
                                                            .custom(subtle)
                                                            .small()
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.cancel_job();
                                                                    let json = this
                                                                        .inspector
                                                                        .read(cx)
                                                                        .value();
                                                                    if report(
                                                                        &mut this.status,
                                                                        this.state.inspect(&json),
                                                                        "View Spec updated",
                                                                    )
                                                                    .is_some()
                                                                    {
                                                                        this.controls.clear();
                                                                        this.live.invalidate_eval();
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    ),
                                                ),
                                        )
                                    }),
                            )
                    })
                    .when(!has_view && self.choice.is_none(), |body| {
                        body.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme::ink_muted())
                                .child("Ask Dendrite to project a table, chart, checklist, or summary from this note, or run Suggest."),
                        )
                    })
                    .when(has_pills, |body| {
                        body.child(
                            div()
                                .pt_2()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .children(self.state.pinned.iter().map(|spec| {
                                    let id = spec.id;
                                    let active = active_view_id == Some(id);
                                    Button::new(SharedString::from(format!("pinned-{}", id.0)))
                                        .label(spec.label.clone())
                                        .disabled(scenario)
                                        .custom(if active { active_chip } else { neutral_chip })
                                        .shadow(theme::shadow_chip())
                                        .rounded(px(theme::RADIUS_MD))
                                        .xsmall()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.cancel_job();
                                            if report(
                                                &mut this.status,
                                                this.state.show_pinned(id),
                                                "",
                                            )
                                            .is_some()
                                            {
                                                this.activate_view_ui();
                                            }
                                            this.schedule_drift(window, cx);
                                            cx.notify();
                                        }))
                                }))
                                .children(suggestions.into_iter().map(|suggestion| {
                                    let mut button = Button::new(SharedString::from(suggestion.id))
                                        .label(suggestion.label)
                                        .disabled(scenario)
                                        .custom(neutral_chip)
                                        .shadow(theme::shadow_chip())
                                        .rounded(px(theme::RADIUS_MD))
                                        .xsmall()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_job();
                                            if report(
                                                &mut this.status,
                                                this.state.install(suggestion.view.clone()),
                                                "",
                                            )
                                            .is_some()
                                            {
                                                this.activate_view_ui();
                                            }
                                            cx.notify();
                                        }));
                                    if !suggestion.description.trim().is_empty() {
                                        button = button.tooltip(suggestion.description);
                                    }
                                    button
                                })),
                        )
                    }),
            )
            // Bottom-anchored Ask Dendrite composer card
            .child(
                div()
                    .flex_shrink_0()
                    .px_3p5()
                    .py_3()
                    .border_t_1()
                    .border_color(theme::border_subtle())
                    .child(
                        div()
                            .bg(theme::surface_elevated())
                            .border_1()
                            .border_color(theme::border_card())
                            .rounded(px(theme::RADIUS_XL))
                            .shadow(theme::shadow_card())
                            .px_3p5()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(Input::new(&self.ask).disabled(scenario).appearance(false).small())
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
                                            .gap_1p5()
                                            .child(
                                                Button::new("suggest-ai")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .px_2()
                                                    .rounded(px(theme::RADIUS_MD))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .text_size(px(12.))
                                                            .text_color(theme::ink_secondary())
                                                            .child(icons::icon_sized(
                                                                icons::SPARKLES,
                                                                13.0,
                                                                theme::ink_muted(),
                                                            ))
                                                            .child("Suggest"),
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        if this.flush_editor(cx) {
                                                            this.run(
                                                                Job::Analyze(
                                                                    this.selection.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    })),
                                            )
                                            .when(self.suggest_busy, |row| {
                                                row.child(
                                                    Button::new("cancel-suggest")
                                                        .ghost()
                                                        .xsmall()
                                                        .compact()
                                                        .cursor_pointer()
                                                        .tooltip("Cancel AI analysis")
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme::ink_muted())
                                                                .child("Thinking… ×"),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.cancel_suggest_job();
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(
                                        Button::new("generate")
                                            .disabled(scenario)
                                            .custom(theme::primary_icon_button(cx))
                                            .small()
                                            .size(px(28.))
                                            .px_0()
                                            .rounded(px(theme::RADIUS_MD))
                                            .tooltip("Generate view")
                                            .child(icons::icon_sized(
                                                icons::ARROW_UP,
                                                14.5,
                                                theme::accent_ink(),
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.generate(window, cx)
                                            })),
                                    ),
                            ),
                    ),
            )
    }

    pub(super) fn primitive(
        &mut self,
        view: EvaluatedView,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = div().flex().flex_col().gap_2();
        let scenario = self.is_scenario();
        match view {
            EvaluatedView::Stack {
                direction,
                children,
            } => {
                panel
                    .when(direction == LayoutDirection::Horizontal, |panel| {
                        panel.flex_row().flex_wrap().gap_3()
                    })
                    .children(children.into_iter().enumerate().map(|(i, child)| {
                        self.primitive(child, &format!("{path}-{i}"), window, cx)
                    }))
                    .into_any_element()
            }
            EvaluatedView::Metric { label, value, unit } => div()
                .bg(theme::canvas())
                .border_1()
                .border_color(theme::border_subtle())
                .rounded(px(theme::RADIUS_LG))
                .shadow(theme::shadow_chip())
                .p_3p5()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_xs().text_color(theme::ink_muted()).child(label))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(26.))
                                .font_semibold()
                                .text_color(theme::ink())
                                .child(scalar(&value)),
                        )
                        .when_some(unit.filter(|u| !u.is_empty()), |row, unit| {
                            row.child(div().text_sm().text_color(theme::ink_muted()).child(unit))
                        }),
                )
                .into_any_element(),
            EvaluatedView::GroupedList { groups } => div()
                .flex()
                .flex_col()
                .gap_3()
                .children(groups.into_iter().map(|(group, items)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(theme::ink())
                                .child(group),
                        )
                        .child(
                            div()
                                .bg(theme::canvas())
                                .border_1()
                                .border_color(theme::border_subtle())
                                .rounded(px(theme::RADIUS_LG))
                                .shadow(theme::shadow_chip())
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .children(items.iter().enumerate().map(|(index, item)| {
                                    div()
                                        .px_3()
                                        .py_2()
                                        .text_sm()
                                        .text_color(theme::ink_secondary())
                                        .when(index > 0, |row| {
                                            row.border_t_1().border_color(theme::border_subtle())
                                        })
                                        .child(scalar(item))
                                })),
                        )
                }))
                .into_any_element(),
            EvaluatedView::Table { columns, rows } => div()
                .bg(theme::canvas())
                .border_1()
                .border_color(theme::border_subtle())
                .rounded(px(theme::RADIUS_LG))
                .shadow(theme::shadow_chip())
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    table_row(columns.into_iter().map(|column| column.label))
                        .px_3()
                        .py_2()
                        .bg(theme::surface_subtle())
                        .border_b_1()
                        .border_color(theme::border_subtle())
                        .text_xs()
                        .font_medium()
                        .text_color(theme::ink_muted()),
                )
                .children(rows.into_iter().enumerate().map(|(index, row)| {
                    table_row(row.iter().map(scalar))
                        .px_3()
                        .py_2()
                        .text_sm()
                        .text_color(theme::ink())
                        .when(index > 0, |row| {
                            row.border_t_1().border_color(theme::border_subtle())
                        })
                }))
                .into_any_element(),
            EvaluatedView::Checklist { items } => {
                let checklist_matches: Vec<Option<usize>> = {
                    let doc_items = self
                        .live_model()
                        .map(|m| m.0.checklist_items.as_slice())
                        .unwrap_or(&[]);
                    items
                        .iter()
                        .enumerate()
                        .map(|(idx, item)| {
                            doc_items
                                .iter()
                                .find(|d| d.text == item.text)
                                .map(|d| d.index)
                                .or_else(|| doc_items.get(idx).map(|d| d.index))
                        })
                        .collect()
                };
                div()
                    .bg(theme::canvas())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .rounded(px(theme::RADIUS_LG))
                    .shadow(theme::shadow_chip())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .children(items.into_iter().enumerate().map(|(index, item)| {
                        let checked = item.checked;
                        let matched_idx = checklist_matches.get(index).copied().flatten();
                        div()
                            .id(SharedString::from(format!("{path}-chk-{index}")))
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(index > 0, |row| {
                                row.border_t_1().border_color(theme::border_subtle())
                            })
                            .when_some(matched_idx, |row, doc_idx| {
                                row.cursor_pointer()
                                    .hover(|s| s.bg(theme::sidebar_hover()))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_checklist_item(doc_idx, !checked, window, cx);
                                    }))
                            })
                            .child(
                                div()
                                    .w(px(14.))
                                    .h(px(14.))
                                    .flex_shrink_0()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(if checked {
                                        theme::accent()
                                    } else {
                                        theme::border_strong()
                                    })
                                    .bg(if checked {
                                        theme::accent()
                                    } else {
                                        theme::canvas()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(theme::accent_ink())
                                    .child(if checked { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(if checked {
                                        theme::ink_muted()
                                    } else {
                                        theme::ink()
                                    })
                                    .child(item.text),
                            )
                    }))
                    .into_any_element()
            }
            EvaluatedView::SimpleChart {
                kind,
                title,
                points,
            } => {
                let accent = theme::accent();
                let graph = match kind {
                    ChartKind::Bar => BarChart::new(points.clone())
                        .x(|point| point.0.clone())
                        .y(|point| point.1)
                        .fill(move |_| accent)
                        .into_any_element(),
                    ChartKind::Line => LineChart::new(points.clone())
                        .x(|point| point.0.clone())
                        .y(|point| point.1)
                        .stroke(accent)
                        .dot()
                        .into_any_element(),
                    ChartKind::Pie => PieChart::new(
                        points
                            .iter()
                            .enumerate()
                            .filter(|(_, point)| point.1 > 0.)
                            .map(|(i, point)| (point.1 as f32, theme::chart_color(i))),
                    )
                    .value(|point| point.0)
                    .color(|point| point.1)
                    .into_any_element(),
                };
                div()
                    .bg(theme::canvas())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .rounded(px(theme::RADIUS_LG))
                    .shadow(theme::shadow_chip())
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(theme::ink())
                            .child(title),
                    )
                    .when(
                        points
                            .iter()
                            .any(|point| kind != ChartKind::Pie || point.1 > 0.),
                        |panel| panel.child(div().h(px(150.)).child(graph)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(points.into_iter().map(|(label, value)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_xs()
                                    .child(div().text_color(theme::ink_muted()).child(label))
                                    .child(
                                        div()
                                            .font_medium()
                                            .text_color(theme::ink())
                                            .child(value.to_string()),
                                    )
                            })),
                    )
                    .into_any_element()
            }
            EvaluatedView::FilterBar {
                target_var,
                placeholder,
            } => {
                let value = self
                    .state
                    .filters
                    .get(&target_var)
                    .cloned()
                    .unwrap_or_default();
                self.text_control(
                    format!("filter-{path}"),
                    placeholder,
                    value,
                    target_var,
                    None,
                    true,
                    window,
                    cx,
                )
            }
            EvaluatedView::Button { id, label, action } => {
                Button::new(SharedString::from(format!("{path}-{id}")))
                    .label(label)
                    .disabled(scenario)
                    .custom(theme::subtle_button(cx))
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match &action {
                            ButtonAction::ApplyToNote => this.apply_view(window, cx),
                            ButtonAction::Recompile => this.revise(None, false, window, cx),
                            ButtonAction::ResetControls => {
                                this.controls.clear();
                                this.state.filters.clear();
                                report(&mut this.status, this.state.reset_controls(), "");
                            }
                            ButtonAction::SetControl { control_id, value } => {
                                this.controls.clear();
                                report(
                                    &mut this.status,
                                    this.state.control(control_id.clone(), value.clone()),
                                    "",
                                );
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            EvaluatedView::Control {
                id,
                label,
                input,
                value,
                bind,
            } => {
                let key = format!("{path}-{id}");
                let is_bound = bind.is_some()
                    || (matches!(input, ControlInput::Slider { .. })
                        && self
                            .live_model()
                            .is_some_and(|m| m.0.match_binding(None, &id, &label).is_some()));
                let control = match (input, value) {
                    (ControlInput::Checkbox, ControlValue::Bool(value)) => {
                        let cb_label = label.clone();
                        let cb_bind = bind.clone();
                        Checkbox::new(SharedString::from(key))
                            .checked(value)
                            .on_click(cx.listener(move |this, value: &bool, window, cx| {
                                this.change_control(
                                    id.clone(),
                                    cb_label.clone(),
                                    cb_bind.clone(),
                                    ControlValue::Bool(*value),
                                    true,
                                    window,
                                    cx,
                                );
                            }))
                            .into_any_element()
                    }
                    (ControlInput::TextInput { placeholder }, ControlValue::Text(value)) => self
                        .text_control(key, placeholder, value, id, bind.clone(), false, window, cx),
                    (ControlInput::Select { options }, ControlValue::Text(value)) => {
                        let sel_label = label.clone();
                        let sel_bind = bind.clone();
                        let selected_index = options
                            .iter()
                            .position(|item| item == &value)
                            .map(IndexPath::new);
                        let (state, _) = self.controls.selects.entry(key).or_insert_with(|| {
                            let items = options
                                .into_iter()
                                .map(SharedString::from)
                                .collect::<Vec<_>>();
                            let state = cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(items),
                                    selected_index,
                                    window,
                                    cx,
                                )
                            });
                            let subscription = cx.subscribe_in(
                                &state,
                                window,
                                move |this,
                                      _,
                                      event: &SelectEvent<SearchableVec<SharedString>>,
                                      window,
                                      cx| {
                                    if this.syncing_controls {
                                        return;
                                    }
                                    if let SelectEvent::Confirm(Some(value)) = event {
                                        this.change_control(
                                            id.clone(),
                                            sel_label.clone(),
                                            sel_bind.clone(),
                                            ControlValue::Text(value.to_string()),
                                            true,
                                            window,
                                            cx,
                                        );
                                    }
                                },
                            );
                            (state, subscription)
                        });
                        if state.read(cx).selected_index(cx) != selected_index {
                            self.syncing_controls = true;
                            state.update(cx, |state, cx| {
                                state.set_selected_index(selected_index, window, cx);
                            });
                            self.syncing_controls = false;
                        }
                        Select::new(state).small().into_any_element()
                    }
                    (ControlInput::RadioGroup { options }, ControlValue::Text(value)) => {
                        let rg_label = label.clone();
                        let rg_bind = bind.clone();
                        RadioGroup::vertical(SharedString::from(key.clone()))
                            .selected_index(options.iter().position(|option| option == &value))
                            .children(options.iter().enumerate().map(|(index, option)| {
                                Radio::new(SharedString::from(format!("{key}-{index}")))
                                    .label(option.clone())
                            }))
                            .on_click(cx.listener(move |this, index: &usize, window, cx| {
                                if let Some(option) = options.get(*index) {
                                    this.change_control(
                                        id.clone(),
                                        rg_label.clone(),
                                        rg_bind.clone(),
                                        ControlValue::Text(option.clone()),
                                        true,
                                        window,
                                        cx,
                                    );
                                }
                            }))
                            .into_any_element()
                    }
                    (ControlInput::Slider { min, max, step }, ControlValue::Number(value)) => {
                        let original = (min, max, step);
                        let (min, max, step, initial) =
                            (min as f32, max as f32, step as f32, value as f32);
                        if [min, max, step, initial].into_iter().all(f32::is_finite)
                            && min < max
                            && step > 0.0
                        {
                            let initial = initial.clamp(min, max);
                            let sl_bind = bind.clone();
                            let (state, _) =
                                self.controls.sliders.entry(key).or_insert_with(|| {
                                    let state = cx.new(|_| {
                                        SliderState::new()
                                            .max(max)
                                            .min(min)
                                            .step(step)
                                            .default_value(initial)
                                    });
                                    let binding_label = label.clone();
                                    let subscription = cx.subscribe_in(
                                        &state,
                                        window,
                                        move |this, _, event: &SliderEvent, window, cx| {
                                            if this.syncing_controls {
                                                return;
                                            }
                                            let SliderEvent::Change(value) = event;
                                            if let Some(value) = live::slider_number(
                                                value.start(),
                                                original.0,
                                                original.1,
                                                original.2,
                                            ) {
                                                this.change_control(
                                                    id.clone(),
                                                    binding_label.clone(),
                                                    sl_bind.clone(),
                                                    ControlValue::Number(value),
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    );
                                    (state, subscription)
                                });
                            if state.read(cx).value().start() != initial {
                                self.syncing_controls = true;
                                state.update(cx, |state, cx| state.set_value(initial, window, cx));
                                self.syncing_controls = false;
                            }
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(Slider::new(state))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::ink_muted())
                                        .child(value.to_string()),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .text_xs()
                                .text_color(theme::danger())
                                .child("Invalid slider range")
                                .into_any_element()
                        }
                    }
                    _ => div()
                        .text_xs()
                        .text_color(theme::danger())
                        .child("Invalid control value")
                        .into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::ink_secondary())
                                    .child(label),
                            )
                            .when(is_bound, |row| {
                                row.child(
                                    div()
                                        .px_1()
                                        .rounded(px(theme::RADIUS_SM))
                                        .bg(theme::tint_warm())
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::claude_warm())
                                        .child("↔ Note"),
                                )
                            }),
                    )
                    .child(control)
                    .into_any_element()
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "single renderer for text controls and filters"
    )]
    fn text_control(
        &mut self,
        key: String,
        placeholder: String,
        value: String,
        id: String,
        bind: Option<notes_domain::SourceBinding>,
        filter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (state, _) = self.controls.text.entry(key).or_insert_with(|| {
            let state = field(&placeholder, window, cx);
            state.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            let subscription =
                cx.subscribe_in(&state, window, move |this, input, event, window, cx| {
                    if this.syncing_controls {
                        return;
                    }
                    if matches!(event, InputEvent::Change) {
                        let next_value = input.read(cx).value().to_string();
                        if filter {
                            this.state.filters.insert(id.clone(), next_value);
                            this.live.invalidate_eval();
                            cx.notify();
                        } else {
                            this.change_control(
                                id.clone(),
                                id.clone(),
                                bind.clone(),
                                ControlValue::Text(next_value),
                                false,
                                window,
                                cx,
                            );
                            if !this.is_scenario() {
                                this.schedule_save(window, cx);
                            }
                        }
                    }
                });
            (state, subscription)
        });
        if state.read(cx).value().as_ref() != value {
            self.syncing_controls = true;
            state.update(cx, |input, cx| input.set_value(value, window, cx));
            self.syncing_controls = false;
        }
        Input::new(state).small().into_any_element()
    }
}

pub(super) fn inline_summary(view: &EvaluatedView) -> Option<String> {
    Some(match view {
        EvaluatedView::Stack { children, .. } => children.iter().find_map(inline_summary)?,
        EvaluatedView::Metric { label, value, unit } => {
            let unit = unit.as_deref().unwrap_or_default();
            format!("{label}: {} {unit}", scalar(value))
                .trim_end()
                .to_owned()
        }
        EvaluatedView::Table { rows, .. } => format!("{} rows", rows.len()),
        EvaluatedView::GroupedList { groups } => {
            let count = groups.values().map(Vec::len).sum::<usize>();
            format!("{count} items in {} groups", groups.len())
        }
        EvaluatedView::Checklist { items } => {
            let checked = items.iter().filter(|item| item.checked).count();
            format!("{checked} of {} complete", items.len())
        }
        EvaluatedView::SimpleChart { title, points, .. } => {
            if let Some((label, value)) = points.first() {
                format!("{title}: {label} {value}")
            } else {
                format!("{title}: no data")
            }
        }
        _ => return None,
    })
}

fn table_row(values: impl IntoIterator<Item = String>) -> gpui::Div {
    div().flex().gap_2().children(
        values
            .into_iter()
            .map(|value| div().flex_1().min_w_0().truncate().child(value)),
    )
}

#[cfg(test)]
mod inline_summary_tests {
    use notes_domain::LayoutDirection;
    use notes_eval::{EvalValue, EvaluatedView};

    #[test]
    fn collapsed_card_reports_current_evaluated_value() {
        let evaluated = |value| EvaluatedView::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                EvaluatedView::FilterBar {
                    target_var: "items".into(),
                    placeholder: "Filter".into(),
                },
                EvaluatedView::Metric {
                    label: "Total".into(),
                    value: EvalValue::Number(value),
                    unit: Some("USD".into()),
                },
            ],
        };
        assert_eq!(
            super::inline_summary(&evaluated(21.0)).as_deref(),
            Some("Total: 21 USD")
        );
        assert_eq!(
            super::inline_summary(&evaluated(29.0)).as_deref(),
            Some("Total: 29 USD")
        );
    }
}
