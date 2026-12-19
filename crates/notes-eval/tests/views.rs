use notes_domain::{Expr, ExtractionRule, ViewPrimitive};
use notes_eval::{EvalContext, EvalValue, eval_expr, evaluate_view, extract_vars};

#[test]
fn uses_extracted_values_in_the_deterministic_runtime() {
    let vars = extract_vars(
        "rent: 900\nrent went up\n",
        &[ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "expenses".into(),
        }],
    );
    assert_eq!(
        vars["expenses"],
        EvalValue::Record([("rent".into(), EvalValue::Number(900.))].into())
    );
    let ctx = EvalContext {
        vars,
        ..Default::default()
    };
    assert_eq!(
        eval_expr(&Expr::Count(Box::new(Expr::Var("expenses".into()))), &ctx),
        Ok(EvalValue::Number(1.))
    );
}

use notes_domain::{
    ButtonAction, ChartKind, CompareOp, ControlValue, LayoutDirection, NoteId, TableColumn,
    ViewSpec, ViewSpecId,
};
use notes_eval::{ControlInput, EvalError, EvaluatedView};

fn var(name: &str) -> Expr {
    Expr::Var(name.into())
}

fn record(fields: &[(&str, EvalValue)]) -> EvalValue {
    EvalValue::Record(
        fields
            .iter()
            .map(|(name, val)| ((*name).into(), val.clone()))
            .collect(),
    )
}

#[test]
fn evaluates_every_expression_with_typed_results() {
    use EvalValue::{Bool, List, Number, Text};
    let note = NoteId::from_u128(3);
    let one = record(&[("kind", Text("food".into())), ("amount", Number(1.))]);
    let two = record(&[("kind", Text("trip".into())), ("amount", Number(2.))]);
    let mut ctx = EvalContext::default();
    ctx.vars
        .insert("values".into(), List(vec![Number(2.), Number(4.)]));
    ctx.vars
        .insert("rows".into(), List(vec![one.clone(), two.clone()]));
    ctx.controls
        .insert("limit".into(), ControlValue::Number(6.));
    ctx.note_texts.insert(note, "Fuel = 8".into());
    ctx.note_vars
        .insert(note, [("fuel".into(), Number(8.))].into());
    let n = |f| Box::new(Expr::Number(f));
    let values = || Box::new(var("values"));
    let rows = || Box::new(var("rows"));

    for (expr, expected) in [
        (Expr::Text("note".into()), Text("note".into())),
        (Expr::Bool(false), Bool(false)),
        (Expr::Number(0.5), Number(0.5)),
        (Expr::Control("limit".into()), Number(6.)),
        (Expr::NoteText(note), Text("Fuel = 8".into())),
        (
            Expr::NoteVar {
                note_id: note,
                var: "fuel".into(),
            },
            Number(8.),
        ),
        (Expr::Add(n(6.), n(4.)), Number(10.)),
        (Expr::Sub(n(6.), n(4.)), Number(2.)),
        (Expr::Mul(n(6.), n(4.)), Number(24.)),
        (Expr::Div(n(6.), n(4.)), Number(1.5)),
        (Expr::Neg(n(6.)), Number(-6.)),
        (Expr::Sum(values()), Number(6.)),
        (Expr::Avg(values()), Number(3.)),
        (Expr::Min(values()), Number(2.)),
        (Expr::Max(values()), Number(4.)),
        (Expr::Count(values()), Number(2.)),
        (
            Expr::If {
                cond: Box::new(Expr::Bool(true)),
                then_branch: n(8.),
                else_branch: n(f64::NAN),
            },
            Number(8.),
        ),
        (
            Expr::Filter {
                input: rows(),
                field: "amount".into(),
                op: CompareOp::Gt,
                value: n(1.),
            },
            List(vec![two.clone()]),
        ),
        (
            Expr::SortBy {
                input: rows(),
                field: "amount".into(),
                descending: true,
            },
            List(vec![two.clone(), one.clone()]),
        ),
        (
            Expr::GroupBy {
                input: rows(),
                field: "kind".into(),
            },
            record(&[("food", List(vec![one])), ("trip", List(vec![two]))]),
        ),
    ] {
        assert_eq!(eval_expr(&expr, &ctx), Ok(expected), "{expr:?}");
    }
    for (op, expected) in [
        (CompareOp::Eq, false),
        (CompareOp::Ne, true),
        (CompareOp::Lt, true),
        (CompareOp::Le, true),
        (CompareOp::Gt, false),
        (CompareOp::Ge, false),
    ] {
        assert_eq!(
            eval_expr(
                &Expr::Compare {
                    left: n(1.),
                    op,
                    right: n(2.)
                },
                &ctx
            ),
            Ok(Bool(expected))
        );
    }
    assert_eq!(
        eval_expr(
            &Expr::Compare {
                left: Box::new(Expr::Text("hello world".into())),
                op: CompareOp::Contains,
                right: Box::new(Expr::Text("world".into())),
            },
            &ctx
        ),
        Ok(Bool(true))
    );
    assert_eq!(
        eval_expr(&Expr::Div(n(6.), n(-0.)), &ctx),
        Err(EvalError::DivisionByZero)
    );
    assert_eq!(
        eval_expr(&Expr::Min(Box::new(var("absent"))), &ctx),
        Err(EvalError::MissingVariable("absent".into()))
    );
    assert_eq!(
        eval_expr(&Expr::Mul(n(f64::MAX), n(2.)), &ctx),
        Err(EvalError::NonFiniteNumber)
    );
}

#[test]
fn extraction_rules_match_literals_templates_tables_and_note_aliases() {
    let note = NoteId::from_u128(3);
    let vars = extract_vars(
        "fee: 5\nrent: 900\n- Food = -2.5\n- Travel = 3\n\n| Team | Score |\n| --- | ---: |\n| Blue | 12 |\n",
        &[
            ExtractionRule::KeyValueNumbers {
                pattern: "fee".into(),
                output_var: "fee_only".into(),
            },
            ExtractionRule::KeyValueNumbers {
                pattern: "{key}: {value}".into(),
                output_var: "expenses".into(),
            },
            ExtractionRule::LineItems {
                pattern: "{name} = {amount}".into(),
                fields: vec!["name".into(), "amount".into()],
                output_var: "items".into(),
            },
            ExtractionRule::TableRows {
                columns: vec!["Score".into()],
                output_var: "scores".into(),
            },
            ExtractionRule::NoteReference {
                note_id: note,
                alias: "source".into(),
            },
        ],
    );
    use EvalValue::{List, Number, Text};
    assert_eq!(vars["fee_only"], record(&[("fee", Number(5.))]));
    assert_eq!(
        vars["expenses"],
        record(&[("fee", Number(5.)), ("rent", Number(900.))])
    );
    assert_eq!(
        vars["items"],
        List(vec![
            record(&[("name", Text("Food".into())), ("amount", Number(-2.5))]),
            record(&[("name", Text("Travel".into())), ("amount", Number(3.))]),
        ])
    );
    assert_eq!(
        vars["scores"],
        List(vec![record(&[("Score", Number(12.))])])
    );
    assert_eq!(vars["source"], Text(note.0.to_string()));
}

#[test]
fn renders_each_primitive_and_respects_live_control_precedence() {
    use ViewPrimitive::*;
    let source_note = NoteId::from_u128(1);
    let column = TableColumn {
        field: "value".into(),
        label: "Amount".into(),
    };
    let spec = ViewSpec {
        id: ViewSpecId::from_u128(1),
        source_note,
        label: "Overview".into(),
        pinned: false,
        referenced_notes: vec![],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        extraction_rules: vec![
            ExtractionRule::LineItems {
                pattern: String::new(),
                fields: vec!["key".into(), "value".into()],
                output_var: "rows".into(),
            },
            ExtractionRule::LineItems {
                pattern: String::new(),
                fields: vec!["text".into(), "checked".into()],
                output_var: "todos".into(),
            },
        ],
        controls_state: [("scale".into(), ControlValue::Number(9.))].into(),
        primitive: Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                Metric {
                    label: "Scale".into(),
                    value: Expr::Control("scale".into()),
                    unit: Some("x".into()),
                },
                GroupedList {
                    group_by: "key".into(),
                    sort_by: Some("value".into()),
                    descending: true,
                    items: var("rows"),
                },
                Table {
                    columns: vec![column.clone()],
                    rows: var("rows"),
                    sort_by: Some("value".into()),
                    descending: true,
                },
                Checklist {
                    items: var("todos"),
                },
                SimpleChart {
                    kind: ChartKind::Bar,
                    title: "Amounts".into(),
                    x_field: "key".into(),
                    y_field: "value".into(),
                    data: var("rows"),
                },
                FilterBar {
                    target_var: "rows".into(),
                    placeholder: "Find".into(),
                },
                Slider {
                    id: "scale".into(),
                    label: "Scale".into(),
                    min: 0.,
                    max: 10.,
                    step: 1.,
                    default_value: 2.,
                    bind: None,
                },
                Button {
                    id: "reset".into(),
                    label: "Reset".into(),
                    action: ButtonAction::ResetControls,
                },
                Select {
                    id: "sort".into(),
                    label: "Sort".into(),
                    options: vec!["Name".into()],
                    default_value: "Name".into(),
                    bind: None,
                },
                Checkbox {
                    id: "checked".into(),
                    label: "Done".into(),
                    default_value: false,
                    bind: None,
                },
                RadioGroup {
                    id: "mode".into(),
                    label: "Mode".into(),
                    options: vec!["List".into()],
                    default_value: "List".into(),
                    bind: None,
                },
                TextInput {
                    id: "query".into(),
                    label: "Query".into(),
                    placeholder: "Search".into(),
                    default_value: String::new(),
                    bind: None,
                },
            ],
        },
    };
    let mut ctx = EvalContext::default();
    ctx.note_texts.insert(
        source_note,
        "rent: 9\nfood: 2\nrent: 11\n- [x] Book flights".into(),
    );
    let EvaluatedView::Stack { children, .. } = evaluate_view(&spec, &ctx).unwrap() else {
        panic!("expected stack")
    };
    assert!(matches!(
        children[0],
        EvaluatedView::Metric {
            value: EvalValue::Number(9.),
            ..
        }
    ));
    ctx.controls
        .insert("scale".into(), ControlValue::Number(3.));
    let EvaluatedView::Stack {
        direction,
        children,
    } = evaluate_view(&spec, &ctx).unwrap()
    else {
        panic!("expected stack")
    };
    assert_eq!(direction, LayoutDirection::Vertical);
    assert!(matches!(
        children[0],
        EvaluatedView::Metric {
            value: EvalValue::Number(3.),
            ..
        }
    ));
    let EvaluatedView::GroupedList { groups } = &children[1] else {
        panic!("expected groups")
    };
    assert_eq!(
        groups["rent"][0],
        record(&[
            ("key", EvalValue::Text("rent".into())),
            ("value", EvalValue::Number(11.))
        ])
    );
    assert_eq!(
        children[2],
        EvaluatedView::Table {
            columns: vec![column],
            rows: vec![
                vec![EvalValue::Number(11.)],
                vec![EvalValue::Number(9.)],
                vec![EvalValue::Number(2.)]
            ]
        }
    );
    assert_eq!(
        children[3],
        EvaluatedView::Checklist {
            items: vec![notes_eval::ChecklistItem {
                text: "Book flights".into(),
                checked: true
            }]
        }
    );
    let EvaluatedView::SimpleChart { points, .. } = &children[4] else {
        panic!("expected chart")
    };
    assert_eq!(
        points,
        &[
            ("rent".into(), 9.),
            ("food".into(), 2.),
            ("rent".into(), 11.)
        ]
    );
    assert!(
        matches!(&children[5], EvaluatedView::FilterBar {target_var, ..} if target_var == "rows")
    );
    assert!(matches!(
        children[6],
        EvaluatedView::Control {
            value: ControlValue::Number(3.),
            input: ControlInput::Slider { step: 1., .. },
            ..
        }
    ));
    assert!(matches!(
        children[7],
        EvaluatedView::Button {
            action: ButtonAction::ResetControls,
            ..
        }
    ));
    assert!(
        matches!(&children[8], EvaluatedView::Control {input:ControlInput::Select {options}, ..} if options == &["Name"])
    );
    assert!(matches!(
        children[9],
        EvaluatedView::Control {
            value: ControlValue::Bool(false),
            input: ControlInput::Checkbox,
            ..
        }
    ));
    assert!(
        matches!(&children[10], EvaluatedView::Control {input:ControlInput::RadioGroup {options}, ..} if options == &["List"])
    );
    assert!(
        matches!(&children[11], EvaluatedView::Control {input:ControlInput::TextInput {placeholder}, ..} if placeholder == "Search")
    );
}

#[test]
fn chart_and_table_accept_key_value_record_rows_directly() {
    let source_note = NoteId::from_u128(10);
    let markdown = "Gastos mensuales:\n- Arriendo: $820.000\n- Alimentación: $500.000\n- Servicios: $250.000\n- Transporte: $200.000\n";
    let spec = ViewSpec {
        id: ViewSpecId::from_u128(11),
        source_note,
        label: "Expense breakdown".into(),
        pinned: false,
        referenced_notes: vec![],
        extraction_rules: vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "expenses".into(),
        }],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                ViewPrimitive::SimpleChart {
                    kind: ChartKind::Pie,
                    title: "Gastos".into(),
                    x_field: "key".into(),
                    y_field: "value".into(),
                    data: var("expenses"),
                },
                ViewPrimitive::Table {
                    columns: vec![
                        TableColumn {
                            field: "key".into(),
                            label: "Item".into(),
                        },
                        TableColumn {
                            field: "value".into(),
                            label: "Amount".into(),
                        },
                    ],
                    rows: var("expenses"),
                    sort_by: Some("value".into()),
                    descending: true,
                },
            ],
        },
        controls_state: Default::default(),
    };
    let mut ctx = EvalContext::default();
    ctx.note_texts.insert(source_note, markdown.into());
    let EvaluatedView::Stack { children, .. } = evaluate_view(&spec, &ctx).unwrap() else {
        panic!("expected stack");
    };
    let EvaluatedView::SimpleChart { points, .. } = &children[0] else {
        panic!("expected chart");
    };
    assert_eq!(points.len(), 4);
    assert!(points.contains(&("Arriendo".into(), 820_000.0)));
    assert!(points.contains(&("Alimentación".into(), 500_000.0)));
    assert!(points.contains(&("Servicios".into(), 250_000.0)));
    assert!(points.contains(&("Transporte".into(), 200_000.0)));

    let EvaluatedView::Table { rows, .. } = &children[1] else {
        panic!("expected table");
    };
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0][1], EvalValue::Number(820_000.0));
}

#[test]
fn expr_field_and_note_var_evaluate_cross_note_quote() {
    let rates_id = NoteId::from_u128(20);
    let quote_id = NoteId::from_u128(21);
    let quote_md = "Horas desarrollo: 20\nHoras diseño: 12\n";
    let rates_md = "Hora desarrollo: 85\nHora diseño: 70\nDescuento: 10\n";

    let spec = ViewSpec {
        id: ViewSpecId::from_u128(22),
        source_note: quote_id,
        label: "Quote total".into(),
        pinned: true,
        referenced_notes: vec![rates_id],
        extraction_rules: vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "items".into(),
        }],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Metric {
            label: "Total".into(),
            value: Expr::Add(
                Box::new(Expr::Mul(
                    Box::new(Expr::Field {
                        target: Box::new(var("items")),
                        field: "Horas desarrollo".into(),
                    }),
                    Box::new(Expr::NoteVar {
                        note_id: rates_id,
                        var: "Hora desarrollo".into(),
                    }),
                )),
                Box::new(Expr::Mul(
                    Box::new(Expr::Field {
                        target: Box::new(var("items")),
                        field: "Horas diseño".into(),
                    }),
                    Box::new(Expr::NoteVar {
                        note_id: rates_id,
                        var: "Hora diseño".into(),
                    }),
                )),
            ),
            unit: Some("$".into()),
        },
        controls_state: Default::default(),
    };

    let mut ctx = EvalContext::default();
    ctx.note_texts.insert(quote_id, quote_md.into());
    ctx.note_texts.insert(rates_id, rates_md.into());
    let EvaluatedView::Metric { value, .. } = evaluate_view(&spec, &ctx).unwrap() else {
        panic!("expected metric");
    };
    assert_eq!(value, EvalValue::Number(2_540.0));

    ctx.note_texts.insert(
        rates_id,
        "Hora desarrollo: 95\nHora diseño: 70\nDescuento: 10\n".into(),
    );
    let EvaluatedView::Metric { value, .. } = evaluate_view(&spec, &ctx).unwrap() else {
        panic!("expected metric");
    };
    assert_eq!(value, EvalValue::Number(2_740.0));
}

#[test]
fn bullet_pattern_text_coercion_line_item_sum_and_missing_table_column_work() {
    let md = "Tengo $30 millones ahorrados.\n\nGastos mensuales:\n- Arriendo: $820.000\n- Alimentación: $500.000\n- Servicios: $250.000\n- Transporte: $200.000\n";
    let note_id = NoteId::from_u128(30);
    let vars = extract_vars(
        md,
        &[
            ExtractionRule::KeyValueNumbers {
                pattern: "- ".into(),
                output_var: "gastos".into(),
            },
            ExtractionRule::LineItems {
                pattern: "- ".into(),
                fields: vec!["key".into(), "value".into()],
                output_var: "gastos_items".into(),
            },
        ],
    );
    let mut ctx = EvalContext {
        vars,
        ..Default::default()
    };
    let runway = eval_expr(
        &Expr::Div(
            Box::new(Expr::Number(30_000_000.0)),
            Box::new(Expr::Sum(Box::new(var("gastos")))),
        ),
        &ctx,
    )
    .unwrap();
    let EvalValue::Number(months) = runway else {
        panic!("expected number");
    };
    assert!((months - 16.94915254237288).abs() < 1e-9);

    let line_sum = eval_expr(&Expr::Sum(Box::new(var("gastos_items"))), &ctx).unwrap();
    assert_eq!(line_sum, EvalValue::Number(1_770_000.0));

    // Numeric TextInput default_value coerces cleanly inside math expressions.
    let text_input_spec = ViewSpec {
        id: ViewSpecId::from_u128(31),
        source_note: note_id,
        label: "Scaler".into(),
        pinned: false,
        referenced_notes: vec![],
        extraction_rules: vec![],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                ViewPrimitive::TextInput {
                    id: "portions".into(),
                    label: "Porciones".into(),
                    placeholder: "".into(),
                    default_value: "4".into(),
                    bind: None,
                },
                ViewPrimitive::Metric {
                    label: "Factor".into(),
                    value: Expr::Div(
                        Box::new(Expr::Control("portions".into())),
                        Box::new(Expr::Number(4.0)),
                    ),
                    unit: None,
                },
            ],
        },
        controls_state: Default::default(),
    };
    ctx.note_texts.insert(note_id, String::new());
    let EvaluatedView::Stack { children, .. } = evaluate_view(&text_input_spec, &ctx).unwrap()
    else {
        panic!("expected stack");
    };
    assert_eq!(
        children[1],
        EvaluatedView::Metric {
            label: "Factor".into(),
            value: EvalValue::Number(1.0),
            unit: None,
        }
    );

    // Table with one unextracted column renders Null instead of failing the whole view.
    let table_md = "| Área | Presupuesto |\n| --- | --- |\n| Infra | 4500 |\n";
    let table_spec = ViewSpec {
        id: ViewSpecId::from_u128(32),
        source_note: note_id,
        label: "Budget".into(),
        pinned: false,
        referenced_notes: vec![],
        extraction_rules: vec![ExtractionRule::TableRows {
            columns: vec!["Área".into(), "Presupuesto".into()],
            output_var: "rows".into(),
        }],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Table {
            columns: vec![
                TableColumn {
                    field: "Área".into(),
                    label: "Área".into(),
                },
                TableColumn {
                    field: "Saldo".into(),
                    label: "Saldo".into(),
                },
            ],
            rows: var("rows"),
            sort_by: None,
            descending: false,
        },
        controls_state: Default::default(),
    };
    let mut table_ctx = EvalContext::default();
    table_ctx.note_texts.insert(note_id, table_md.into());
    let EvaluatedView::Table { rows, .. } = evaluate_view(&table_spec, &table_ctx).unwrap() else {
        panic!("expected table");
    };
    assert_eq!(
        rows,
        vec![vec![EvalValue::Text("Infra".into()), EvalValue::Null]]
    );
}
