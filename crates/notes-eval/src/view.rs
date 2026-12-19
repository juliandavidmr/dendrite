use std::collections::BTreeMap;

use notes_domain::{
    ButtonAction, ChartKind, ControlValue, LayoutDirection, SourceBinding, TableColumn,
    ViewPrimitive, ViewSpec,
};

use crate::{
    EvalContext, EvalError, EvalValue, extract_note_key_values, extract_vars,
    inline::scan,
    runtime::{MAX_DEPTH, eval, group, sort},
};

#[derive(Clone, Debug, PartialEq)]
pub enum EvaluatedView {
    Stack {
        direction: LayoutDirection,
        children: Vec<Self>,
    },
    Metric {
        label: String,
        value: EvalValue,
        unit: Option<String>,
    },
    GroupedList {
        groups: BTreeMap<String, Vec<EvalValue>>,
    },
    Table {
        columns: Vec<TableColumn>,
        rows: Vec<Vec<EvalValue>>,
    },
    Checklist {
        items: Vec<ChecklistItem>,
    },
    SimpleChart {
        kind: ChartKind,
        title: String,
        points: Vec<(String, f64)>,
    },
    FilterBar {
        target_var: String,
        placeholder: String,
    },
    Button {
        id: String,
        label: String,
        action: ButtonAction,
    },
    Control {
        id: String,
        label: String,
        value: ControlValue,
        input: ControlInput,
        bind: Option<SourceBinding>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ControlInput {
    Slider { min: f64, max: f64, step: f64 },
    Select { options: Vec<String> },
    Checkbox,
    RadioGroup { options: Vec<String> },
    TextInput { placeholder: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChecklistItem {
    pub text: String,
    pub checked: bool,
}

/// Extract from the source note if the caller provides its text. Explicit
/// context variables and live control values override extracted/persisted values.
pub fn evaluate_view(spec: &ViewSpec, ctx: &EvalContext) -> Result<EvaluatedView, EvalError> {
    let source = ctx
        .note_texts
        .get(&spec.source_note)
        .map_or("", String::as_str);
    let mut vars = extract_note_key_values(source);
    vars.extend(
        scan(source, None)
            .into_iter()
            .map(|(key, value)| (key, EvalValue::Number(value))),
    );
    vars.extend(extract_vars(source, &spec.extraction_rules));
    vars.extend(ctx.vars.clone());
    let mut controls = BTreeMap::new();
    defaults(&spec.primitive, &mut controls, MAX_DEPTH)?;
    controls.extend(spec.controls_state.clone());
    controls.extend(ctx.controls.clone());
    render(&spec.primitive, &vars, &controls, ctx, MAX_DEPTH)
}

fn control(
    primitive: &ViewPrimitive,
) -> Option<(
    &str,
    &str,
    ControlValue,
    ControlInput,
    Option<SourceBinding>,
)> {
    use ViewPrimitive::*;
    Some(match primitive {
        Slider {
            id,
            label,
            min,
            max,
            step,
            default_value,
            bind,
        } => (
            id,
            label,
            ControlValue::Number(*default_value),
            ControlInput::Slider {
                min: *min,
                max: *max,
                step: *step,
            },
            bind.clone(),
        ),
        Select {
            id,
            label,
            options,
            default_value,
            bind,
        } => (
            id,
            label,
            ControlValue::Text(default_value.clone()),
            ControlInput::Select {
                options: options.clone(),
            },
            bind.clone(),
        ),
        Checkbox {
            id,
            label,
            default_value,
            bind,
        } => (
            id,
            label,
            ControlValue::Bool(*default_value),
            ControlInput::Checkbox,
            bind.clone(),
        ),
        RadioGroup {
            id,
            label,
            options,
            default_value,
            bind,
        } => (
            id,
            label,
            ControlValue::Text(default_value.clone()),
            ControlInput::RadioGroup {
                options: options.clone(),
            },
            bind.clone(),
        ),
        TextInput {
            id,
            label,
            placeholder,
            default_value,
            bind,
        } => (
            id,
            label,
            ControlValue::Text(default_value.clone()),
            ControlInput::TextInput {
                placeholder: placeholder.clone(),
            },
            bind.clone(),
        ),
        _ => return None,
    })
}

fn defaults(
    primitive: &ViewPrimitive,
    controls: &mut BTreeMap<String, ControlValue>,
    depth: usize,
) -> Result<(), EvalError> {
    let depth = depth.checked_sub(1).ok_or(EvalError::DepthLimit)?;
    match primitive {
        ViewPrimitive::Stack { children, .. } => {
            for child in children {
                defaults(child, controls, depth)?;
            }
        }
        _ => {
            if let Some((id, _, value, _, _)) = control(primitive) {
                controls.insert(id.to_owned(), value);
            }
        }
    }
    Ok(())
}

fn render(
    primitive: &ViewPrimitive,
    vars: &BTreeMap<String, EvalValue>,
    controls: &BTreeMap<String, ControlValue>,
    ctx: &EvalContext,
    depth: usize,
) -> Result<EvaluatedView, EvalError> {
    let depth = depth.checked_sub(1).ok_or(EvalError::DepthLimit)?;
    let run = |expr| eval(expr, vars, controls, ctx, MAX_DEPTH);
    let rows = |expr, field: &Option<String>, descending| {
        let rows = run(expr)?.into_rows()?;
        match field {
            Some(field) => sort(rows, field, descending),
            None => Ok(rows),
        }
    };
    Ok(match primitive {
        ViewPrimitive::Stack {
            direction,
            children,
        } => EvaluatedView::Stack {
            direction: *direction,
            children: children
                .iter()
                .map(|child| render(child, vars, controls, ctx, depth))
                .collect::<Result<_, _>>()?,
        },
        ViewPrimitive::Metric { label, value, unit } => EvaluatedView::Metric {
            label: label.clone(),
            value: run(value)?,
            unit: unit.clone(),
        },
        ViewPrimitive::GroupedList {
            group_by,
            sort_by,
            descending,
            items,
        } => {
            let groups = group(rows(items, sort_by, *descending)?, group_by)?;
            EvaluatedView::GroupedList { groups }
        }
        ViewPrimitive::Table {
            columns,
            rows: input,
            sort_by,
            descending,
        } => {
            let evaluated_rows = rows(input, sort_by, *descending)?;
            if let Some(first_row) = evaluated_rows.first()
                && !columns
                    .iter()
                    .any(|column| first_row.field(&column.field).is_ok())
            {
                return Err(EvalError::MissingField(columns[0].field.clone()));
            }
            EvaluatedView::Table {
                columns: columns.clone(),
                rows: evaluated_rows
                    .iter()
                    .map(|row| {
                        columns
                            .iter()
                            .map(|column| match row.field(&column.field) {
                                Ok(val) => Ok(val.clone()),
                                Err(EvalError::MissingField(_)) => Ok(EvalValue::Null),
                                Err(err) => Err(err),
                            })
                            .collect::<Result<_, _>>()
                    })
                    .collect::<Result<_, _>>()?,
            }
        }
        ViewPrimitive::Checklist { items } => EvaluatedView::Checklist {
            items: run(items)?
                .into_list()?
                .into_iter()
                .map(|item| {
                    if let EvalValue::Text(text) = item {
                        return Ok(ChecklistItem {
                            text,
                            checked: false,
                        });
                    }
                    Ok(ChecklistItem {
                        text: item.field("text")?.scalar_label()?,
                        checked: item.field("checked")?.as_bool()?,
                    })
                })
                .collect::<Result<_, _>>()?,
        },
        ViewPrimitive::SimpleChart {
            kind,
            title,
            x_field,
            y_field,
            data,
        } => EvaluatedView::SimpleChart {
            kind: *kind,
            title: title.clone(),
            points: run(data)?
                .into_rows()?
                .iter()
                .map(|row| {
                    Ok((
                        row.field(x_field)?.scalar_label()?,
                        row.field(y_field)?.as_number()?,
                    ))
                })
                .collect::<Result<_, _>>()?,
        },
        ViewPrimitive::FilterBar {
            target_var,
            placeholder,
        } => EvaluatedView::FilterBar {
            target_var: target_var.clone(),
            placeholder: placeholder.clone(),
        },
        ViewPrimitive::Button { id, label, action } => EvaluatedView::Button {
            id: id.clone(),
            label: label.clone(),
            action: action.clone(),
        },
        ViewPrimitive::Slider { .. }
        | ViewPrimitive::Select { .. }
        | ViewPrimitive::RadioGroup { .. }
        | ViewPrimitive::TextInput { .. }
        | ViewPrimitive::Checkbox { .. } => {
            let (id, label, default, input, bind) = control(primitive).expect("control primitive");
            let value = controls.get(id).unwrap_or(&default);
            if std::mem::discriminant(value) != std::mem::discriminant(&default) {
                return Err(EvalError::TypeMismatch("the control's declared value type"));
            }
            EvaluatedView::Control {
                id: id.to_owned(),
                label: label.to_owned(),
                value: value.clone(),
                input,
                bind,
            }
        }
    })
}
