use std::ops::Deref;

use notes_domain::SourceBinding;
pub(crate) use notes_eval::{
    ChecklistSpan, DocumentEdit, DocumentInput as NumericBinding, DocumentModel, TableCellSpan,
    apply_document_edits, parse_document,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Inputs(pub DocumentModel);

impl Deref for Inputs {
    type Target = [NumericBinding];

    fn deref(&self) -> &Self::Target {
        &self.0.inputs
    }
}

pub(crate) fn discover(source: &str) -> Inputs {
    Inputs(parse_document(source))
}

#[cfg(test)]
pub(crate) fn match_slider<'a>(
    bindings: &'a Inputs,
    id: &str,
    label: &str,
) -> Option<&'a NumericBinding> {
    bindings.0.match_binding(None, id, label)
}

pub(crate) fn match_control<'a>(
    bindings: &'a Inputs,
    bind: Option<&SourceBinding>,
    id: &str,
    label: &str,
) -> Option<&'a NumericBinding> {
    bindings.0.match_binding(bind, id, label)
}

pub(crate) fn match_table_cell<'a>(
    bindings: &'a Inputs,
    row_key: &str,
    column: &str,
) -> Option<&'a TableCellSpan> {
    bindings.0.match_table_cell(row_key, column)
}

pub(crate) fn match_checklist(bindings: &Inputs, index: usize) -> Option<&ChecklistSpan> {
    bindings.0.match_checklist(index)
}

#[cfg(test)]
pub(crate) fn apply(source: &str, edits: &[(&NumericBinding, f64)]) -> Option<String> {
    let current = discover(source);
    let mut doc_edits = Vec::with_capacity(edits.len());
    for &(input, value) in edits {
        if current.0.find_input_by_key(&input.key) != Some(input) {
            return None;
        }
        doc_edits.push(DocumentEdit::SetNumber {
            key: input.key.clone(),
            value,
        });
    }
    apply_document_edits(source, &doc_edits)
}

pub(crate) fn apply_edits(source: &str, edits: &[DocumentEdit]) -> Option<String> {
    apply_document_edits(source, edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notes_eval::smart_step;

    #[test]
    fn bindings_update_only_unique_numeric_literals_and_preserve_surroundings() {
        let source = "# Plan\r\n\r\n- Autobús: €07.50  \r\nunits = 3\r\nTotal = units * 2\r\n";
        let inputs = discover(source);
        assert_eq!(
            inputs
                .iter()
                .map(|input| (
                    input.key.as_str(),
                    &source[input.range.clone()],
                    input.value
                ))
                .collect::<Vec<_>>(),
            [("autobús", "07.50", 7.5), ("units", "3", 3.0)]
        );
        assert_eq!(
            apply(source, &[(&inputs[1], 40.0), (&inputs[0], 8.25)]).as_deref(),
            Some("# Plan\r\n\r\n- Autobús: €08.25  \r\nunits = 40\r\nTotal = units * 2\r\n")
        );
    }

    #[test]
    fn bindings_ignore_code_and_refuse_duplicate_or_computed_labels() {
        let source = "\x60\x60\x60js\nIgnore: 6\n\x60\x60\x60\n    Ignore: 5\n \tIgnore: 4\n- \x60\x60\x60\n  Ignore: 3\n  \x60\x60\x60\n1. ~~~\n   Ignore: 2\n   ~~~\n<PRE>\nIgnore: 1\n</PRE>\n    ~~~\nUnit cost: 10\nunit_cost = 12 * 2\nPrice: 6\nQuantity: 2";
        let inputs = discover(source);
        assert_eq!(
            inputs
                .iter()
                .map(|input| input.label.as_str())
                .collect::<Vec<_>>(),
            ["Price", "Quantity"]
        );
        assert_eq!(match_slider(&inputs, "price", "Price").unwrap().value, 6.0);
        assert!(match_slider(&inputs, "quantity", "Price").is_none());
        assert!(match_slider(&inputs, "unit-cost", "Unit cost").is_none());
        assert!(match_slider(&inputs, "unit-cost", "Price").is_none());
        assert!(match_slider(&inputs, "quantity", "Unit cost").is_none());
        assert!(match_slider(&inputs, "slider-1", "Price").is_some());
    }

    #[test]
    fn bindings_refuse_any_invalid_edit_without_applying_other_changes() {
        let source = "a = 1.25\nB: 15\n";
        let inputs = discover(source);
        let first = &inputs[0];
        let second = &inputs[1];
        assert!(apply(source, &[(first, 1.125), (second, 20.0)]).is_some());
        assert!(apply(source, &[(first, 1.5), (second, f64::INFINITY)]).is_none());
        assert!(apply(source, &[(second, 11.0), (second, 20.0)]).is_none());
        assert!(apply("a = 1.25\nB= 15\n", &[(second, 20.0)]).is_none());
        assert!(apply("a = 1.25\nB: 15\nB: 14\n", &[(second, 20.0)]).is_none());
        assert_eq!(apply(source, &[(first, 1.25)]).as_deref(), Some(source));
        assert_eq!(
            apply(source, &[(second, -0.0)]).as_deref(),
            Some("a = 1.25\nB: 0\n")
        );
    }

    #[test]
    fn bindings_support_thousands_units_tables_and_checklists() {
        let finance = "- Arriendo: $820.000\n- Alimentación: $500.000\n";
        let inputs = discover(finance);
        assert_eq!(inputs[0].value, 820_000.0);
        assert_eq!(
            apply_edits(
                finance,
                &[DocumentEdit::SetNumber {
                    key: "arriendo".into(),
                    value: 750_000.0
                }]
            )
            .as_deref(),
            Some("- Arriendo: $750.000\n- Alimentación: $500.000\n")
        );

        let pizza = "Harina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n";
        let pizza_inputs = discover(pizza);
        assert_eq!(pizza_inputs.len(), 4);
        assert_eq!(
            smart_step(pizza_inputs[1].value, pizza_inputs[1].format),
            0.05
        );
        assert!(
            match_control(
                &pizza_inputs,
                Some(&SourceBinding::Key("harina".into())),
                "x",
                "x"
            )
            .is_some_and(|i| i.value == 1.2)
        );
        assert_eq!(
            apply_edits(
                pizza,
                &[DocumentEdit::SetNumber {
                    key: "harina".into(),
                    value: 0.2
                }]
            )
            .as_deref(),
            Some(
                "Harina (kg): 0.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n"
            )
        );

        let table = "| Área | Presupuesto | Estado |\n| --- | --- | --- |\n| Infra | 4500 | Activo |\n- [ ] Revisar\n";
        let table_inputs = discover(table);
        assert!(match_table_cell(&table_inputs, "infra", "presupuesto").is_some());
        assert!(match_checklist(&table_inputs, 0).is_some());
    }
}
