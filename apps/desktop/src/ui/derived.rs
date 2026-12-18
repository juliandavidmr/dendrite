use std::collections::HashMap;

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme, IndexPath, StyledExt,
    button::Button,
    chart::{BarChart, LineChart, PieChart},
    checkbox::Checkbox,
    input::{Input, InputEvent},
    radio::{Radio, RadioGroup},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    slider::{Slider, SliderEvent, SliderState},
};
use notes_domain::{ButtonAction, ChartKind, ControlValue, LayoutDirection};
use notes_eval::{ControlInput, EvaluatedView};

use super::{Editor, InputEntity, field, report};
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
        let spec = self.state.view.as_ref().expect("active view");
        let (label, pinned) = (spec.label.clone(), spec.pinned);
        let mut panel =
            div()
                .id("derived")
                .w(px(365.))
                .flex_shrink_0()
                .p_4()
                .border_l_1()
                .border_color(cx.theme().border)
                .flex()
                .flex_col()
                .gap_3()
                .overflow_y_scroll()
                .child(div().text_lg().child(label))
                .when(self.state.drift(), |panel| {
                    panel.child(div().text_sm().child("Structure changed"))
                })
                .when(self.busy, |panel| {
                    panel.child(div().text_sm().child("Updating view…"))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("pin")
                                .label(if pinned { "Unpin" } else { "Pin" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_job();
                                    report(&mut this.status, this.state.pin(!pinned), "");
                                    cx.notify();
                                })),
                        )
                        .child(Button::new("recompile").label("Recompile").on_click(
                            cx.listener(|this, _, window, cx| this.revise(None, false, window, cx)),
                        ))
                        .child(Button::new("apply").label("Apply to Note").on_click(
                            cx.listener(|this, _, window, cx| this.apply_view(window, cx)),
                        ))
                        .child(
                            Button::new("dismiss")
                                .label("Dismiss")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_job();
                                    this.inspecting = false;
                                    this.controls.clear();
                                    report(&mut this.status, this.state.dismiss(), "");
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(div().min_w_0().flex_1().child(Input::new(&self.refine)))
                        .child(
                            Button::new("refine").label("Refine").on_click(
                                cx.listener(|this, _, window, cx| this.refine(window, cx)),
                            ),
                        ),
                )
                .child(
                    Button::new("inspect")
                        .label(if self.inspecting {
                            "Hide View Spec"
                        } else {
                            "Inspect View Spec"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.inspecting = !this.inspecting;
                            if this.inspecting
                                && let Some(view) = &this.state.view
                            {
                                match serde_json::to_string_pretty(view) {
                                    Ok(json) => this
                                        .inspector
                                        .update(cx, |input, cx| input.set_value(json, window, cx)),
                                    Err(error) => this.status = error.to_string().into(),
                                }
                            }
                            cx.notify();
                        })),
                );
        if self.inspecting {
            panel = panel.child(Input::new(&self.inspector)).child(
                Button::new("apply-spec")
                    .label("Apply View Spec")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_job();
                        let json = this.inspector.read(cx).value();
                        if report(
                            &mut this.status,
                            this.state.inspect(&json),
                            "View Spec updated",
                        )
                        .is_some()
                        {
                            this.controls.clear();
                        }
                        cx.notify();
                    })),
            );
        }
        match self.state.evaluated() {
            Ok(view) => panel.child(self.primitive(view, "root", window, cx)),
            Err(error) => panel.child(
                div()
                    .text_sm()
                    .child(format!("Cannot evaluate view: {error}")),
            ),
        }
    }

    fn primitive(
        &mut self,
        view: EvaluatedView,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = div().flex().flex_col().gap_2();
        match view {
            EvaluatedView::Stack {
                direction,
                children,
            } => {
                panel
                    .when(direction == LayoutDirection::Horizontal, |panel| {
                        panel.flex_row().flex_wrap()
                    })
                    .children(children.into_iter().enumerate().map(|(i, child)| {
                        self.primitive(child, &format!("{path}-{i}"), window, cx)
                    }))
                    .into_any_element()
            }
            EvaluatedView::Metric { label, value, unit } => panel
                .child(label)
                .child(div().text_xl().child(format!(
                    "{} {}",
                    scalar(&value),
                    unit.unwrap_or_default()
                )))
                .into_any_element(),
            EvaluatedView::GroupedList { groups } => panel
                .children(groups.into_iter().map(|(group, items)| {
                    div().child(div().font_bold().child(group)).children(
                        items
                            .iter()
                            .map(|item| div().child(format!("• {}", scalar(item)))),
                    )
                }))
                .into_any_element(),
            EvaluatedView::Table { columns, rows } => panel
                .child(table_row(columns.into_iter().map(|column| column.label)).font_bold())
                .children(
                    rows.into_iter()
                        .map(|row| table_row(row.iter().map(scalar))),
                )
                .into_any_element(),
            EvaluatedView::Checklist { items } => panel
                .children(items.into_iter().map(|item| {
                    div().child(format!(
                        "{} {}",
                        if item.checked { "☑" } else { "☐" },
                        item.text
                    ))
                }))
                .into_any_element(),
            EvaluatedView::SimpleChart {
                kind,
                title,
                points,
            } => {
                let color = cx.theme().primary;
                let graph = match kind {
                    ChartKind::Bar => BarChart::new(points.clone())
                        .x(|point| point.0.clone())
                        .y(|point| point.1)
                        .fill(move |_| color)
                        .into_any_element(),
                    ChartKind::Line => LineChart::new(points.clone())
                        .x(|point| point.0.clone())
                        .y(|point| point.1)
                        .stroke(color)
                        .dot()
                        .into_any_element(),
                    ChartKind::Pie => {
                        let palette = [0x586cda, 0x26a58a, 0xdd953d, 0xb762bc, 0x548bbf];
                        PieChart::new(
                            points
                                .iter()
                                .enumerate()
                                .filter(|(_, point)| point.1 > 0.)
                                .map(|(i, point)| (point.1 as f32, palette[i % palette.len()])),
                        )
                        .value(|point| point.0)
                        .color(|point| gpui::rgb(point.1))
                        .into_any_element()
                    }
                };
                panel
                    .child(title)
                    .when(
                        points
                            .iter()
                            .any(|point| kind != ChartKind::Pie || point.1 > 0.),
                        |panel| panel.child(div().h(px(150.)).child(graph)),
                    )
                    .children(
                        points.into_iter().map(|(label, value)| {
                            div().text_sm().child(format!("{label}: {value}"))
                        }),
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
                    true,
                    window,
                    cx,
                )
            }
            EvaluatedView::Button { id, label, action } => {
                Button::new(SharedString::from(format!("{path}-{id}")))
                    .label(label)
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
            } => {
                let key = format!("{path}-{id}");
                let control = match (input, value) {
                    (ControlInput::Checkbox, ControlValue::Bool(value)) => {
                        Checkbox::new(SharedString::from(key))
                            .checked(value)
                            .on_click(cx.listener(move |this, value: &bool, _, cx| {
                                report(
                                    &mut this.status,
                                    this.state.control(id.clone(), ControlValue::Bool(*value)),
                                    "",
                                );
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                    (ControlInput::TextInput { placeholder }, ControlValue::Text(value)) => {
                        self.text_control(key, placeholder, value, id, false, window, cx)
                    }
                    (ControlInput::Select { options }, ControlValue::Text(value)) => {
                        let (state, _) = self.controls.selects.entry(key).or_insert_with(|| {
                            let selected_index = options
                                .iter()
                                .position(|item| item == &value)
                                .map(IndexPath::new);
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
                            let subscription = cx.subscribe(
                                &state,
                                move |this,
                                      _,
                                      event: &SelectEvent<SearchableVec<SharedString>>,
                                      cx| {
                                    if let SelectEvent::Confirm(Some(value)) = event {
                                        report(
                                            &mut this.status,
                                            this.state.control(
                                                id.clone(),
                                                ControlValue::Text(value.to_string()),
                                            ),
                                            "",
                                        );
                                        cx.notify();
                                    }
                                },
                            );
                            (state, subscription)
                        });
                        Select::new(state).into_any_element()
                    }
                    (ControlInput::RadioGroup { options }, ControlValue::Text(value)) => {
                        RadioGroup::vertical(SharedString::from(key.clone()))
                            .selected_index(options.iter().position(|option| option == &value))
                            .children(options.iter().enumerate().map(|(index, option)| {
                                Radio::new(SharedString::from(format!("{key}-{index}")))
                                    .label(option.clone())
                            }))
                            .on_click(cx.listener(move |this, index: &usize, _, cx| {
                                if let Some(option) = options.get(*index) {
                                    report(
                                        &mut this.status,
                                        this.state.control(
                                            id.clone(),
                                            ControlValue::Text(option.clone()),
                                        ),
                                        "",
                                    );
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    }
                    (ControlInput::Slider { min, max, step }, ControlValue::Number(value)) => {
                        let (min, max, step, initial) =
                            (min as f32, max as f32, step as f32, value as f32);
                        if [min, max, step, initial].into_iter().all(f32::is_finite)
                            && min < max
                            && step > 0.0
                        {
                            let (state, _) =
                                self.controls.sliders.entry(key).or_insert_with(|| {
                                    let state = cx.new(|_| {
                                        SliderState::new()
                                            .max(max)
                                            .min(min)
                                            .step(step)
                                            .default_value(initial.clamp(min, max))
                                    });
                                    let subscription = cx.subscribe(
                                        &state,
                                        move |this, _, event: &SliderEvent, cx| {
                                            let SliderEvent::Change(value) = event;
                                            report(
                                                &mut this.status,
                                                this.state.control(
                                                    id.clone(),
                                                    ControlValue::Number(value.start().into()),
                                                ),
                                                "",
                                            );
                                            cx.notify();
                                        },
                                    );
                                    (state, subscription)
                                });
                            div()
                                .child(Slider::new(state))
                                .child(value.to_string())
                                .into_any_element()
                        } else {
                            div().child("Invalid slider range").into_any_element()
                        }
                    }
                    _ => div().child("Invalid control value").into_any_element(),
                };
                panel.child(label).child(control).into_any_element()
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
        filter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (state, _) = self.controls.text.entry(key).or_insert_with(|| {
            let state = field(&placeholder, window, cx);
            state.update(cx, |input, cx| input.set_value(value, window, cx));
            let subscription = cx.subscribe(&state, move |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if filter {
                        this.state.filters.insert(id.clone(), value);
                    } else {
                        report(
                            &mut this.status,
                            this.state.control(id.clone(), ControlValue::Text(value)),
                            "",
                        );
                    }
                    cx.notify();
                }
            });
            (state, subscription)
        });
        Input::new(state).into_any_element()
    }
}

fn table_row(values: impl IntoIterator<Item = String>) -> gpui::Div {
    div().flex().gap_2().children(
        values
            .into_iter()
            .map(|value| div().flex_1().min_w_0().child(value)),
    )
}
