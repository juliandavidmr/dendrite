use notes_eval::annotate;

#[test]
fn extracts_arithmetic_without_mutating_markdown() {
    let source = "Café\n  (2 + 3) * -4 =  \r\n10 / 0 =\n2026-12-17\n2 + 3";
    let annotations = annotate(source);
    assert_eq!(annotations.len(), 3);
    assert_eq!(&source[annotations[0].source_bytes.clone()], "(2 + 3) * -4");
    assert_eq!(annotations[0].line, 1);
    assert_eq!(annotations[0].expression, "(2 + 3) * -4");
    assert_eq!(annotations[0].display, "-20");
    assert_eq!(annotations[0].value, Some(-20.0));
    assert_eq!(annotations[0].error, None);
    assert_eq!(annotations[1].error.as_deref(), Some("Division by zero"));
    assert_eq!(annotations[1].value, None);
    assert_eq!(annotations[2].value, Some(5.0));
}

#[test]
fn annotates_assignments_and_labeled_expressions_without_markdown_noise() {
    let source = "rent = 900\ngroceries = 200\ntotal = rent + groceries\nAlquiler 900 + super 200\n15% of 240\n(1200 - 350) / 2\n2026-12-17\nhttps://example.com/2+3\nv1.2.3\nSaw 3 birds and 4 dogs\n```\n2 + 3\n```";
    let result = annotate(source);
    assert_eq!(
        result.iter().map(|a| a.value.unwrap()).collect::<Vec<_>>(),
        [900., 200., 1100., 1100., 36., 425.]
    );
    assert_eq!(&source[result[3].source_bytes.clone()], "900 + super 200");
}

#[test]
fn differentiates_dates_and_versions_from_signed_arithmetic() {
    let source = "2026-12-17 =\n(2026-12-17)\n12/17/26\nv1.2.3 + 2\nCafé: -3.5 + 2\nbase = 6\nbase - 2 + 1\n-.25 =";
    let result = annotate(source);
    assert_eq!(
        result.iter().map(|a| a.value.unwrap()).collect::<Vec<_>>(),
        [-1.5, 6., 5., -0.25]
    );
    assert_eq!(&source[result[0].source_bytes.clone()], "-3.5 + 2");
}

#[test]
fn infers_spanish_prose_calculation_and_anchors_to_total_line() {
    let source = "Compré 3 productos de $45.000 cada uno, con un descuento del 15% y envío de $8.000.\n\nTotal a pagar: [ ]";
    let result = annotate(source);
    assert_eq!(result.len(), 1);
    let ann = &result[0];
    assert_eq!(ann.line, 2);
    assert_eq!(&source[ann.source_bytes.clone()], "Total a pagar: [ ]");
    assert_eq!(ann.value, Some(122_750.0));
    assert_eq!(ann.display, "$122.750");
    assert_eq!(ann.error, None);
    assert_eq!(ann.expression, "3 × $45.000 × (1 - 15%) + $8.000");
}

#[test]
fn recalculates_accurately_when_modifying_any_prose_quantity() {
    let modified_qty = "Compré 4 productos de $45.000 cada uno, con un descuento del 15% y envío de $8.000.\n\nTotal a pagar: [ ]";
    let ann = &annotate(modified_qty)[0];
    assert_eq!(ann.value, Some(161_000.0));
    assert_eq!(ann.display, "$161.000");

    let modified_price = "Compré 3 productos de $50.000 cada uno, con un descuento del 15% y envío de $8.000.\n\nTotal a pagar: [ ]";
    let ann = &annotate(modified_price)[0];
    assert_eq!(ann.value, Some(135_500.0));
    assert_eq!(ann.display, "$135.500");

    let modified_discount = "Compré 3 productos de $45.000 cada uno, con un descuento del 20% y envío de $8.000.\n\nTotal a pagar: [ ]";
    let ann = &annotate(modified_discount)[0];
    assert_eq!(ann.value, Some(116_000.0));
    assert_eq!(ann.display, "$116.000");

    let modified_shipping = "Compré 3 productos de $45.000 cada uno, con un descuento del 15% y envío de $10.000.\n\nTotal a pagar: [ ]";
    let ann = &annotate(modified_shipping)[0];
    assert_eq!(ann.value, Some(124_750.0));
    assert_eq!(ann.display, "$124.750");

    let all_modified = "Compré 4 productos de $50.000 cada uno, con un descuento del 20% y envío de $10.000.\n\nTotal a pagar: [ ]";
    let ann = &annotate(all_modified)[0];
    assert_eq!(ann.value, Some(170_000.0));
    assert_eq!(ann.display, "$170.000");
}

#[test]
fn infers_english_prose_calculation_with_comma_thousands() {
    let source =
        "Bought 3 items at $45,000 each with 15% discount and $8,000 shipping.\n\nTotal: [ ]";
    let result = annotate(source);
    assert_eq!(result.len(), 1);
    let ann = &result[0];
    assert_eq!(ann.line, 2);
    assert_eq!(&source[ann.source_bytes.clone()], "Total: [ ]");
    assert_eq!(ann.value, Some(122_750.0));
    assert_eq!(ann.display, "$122,750");
    assert_eq!(ann.expression, "3 × $45,000 × (1 - 15%) + $8,000");
}

#[test]
fn handles_tax_tip_coupons_and_ignores_ordinary_prose() {
    let tax_and_tip = "Subtotal de $100.000 con IVA del 19% y propina del 10% y cupón de $5.000.";
    let result = annotate(tax_and_tip);
    assert_eq!(result.len(), 1);
    let ann = &result[0];
    assert_eq!(ann.line, 0);
    assert_eq!(ann.value, Some(125_900.0));
    assert_eq!(ann.display, "$125.900");
    assert_eq!(ann.expression, "$100.000 × (1 + 19%) × (1 + 10%) - $5.000");

    let ordinary_prose = "I have 3 cats and 2 dogs.\nMeeting on 2026-12-17 at 3pm.\nTengo 2 casas de 3 pisos.\nCompré algo de $80.000.";
    assert!(annotate(ordinary_prose).is_empty());
}

#[test]
fn infers_prose_calculation_with_trailing_currency_words() {
    let source = "Compre 4 manzanas a 3000 pesos colombianos, el total a pagar es:";
    let result = annotate(source);
    assert_eq!(result.len(), 1);
    let ann = &result[0];
    assert_eq!(ann.line, 0);
    assert_eq!(&source[ann.source_bytes.clone()], source);
    assert_eq!(ann.value, Some(12_000.0));
    assert!(
        ann.display.contains("12.000"),
        "display was: {}",
        ann.display
    );
    assert_eq!(ann.display, "$12.000 COP");
    assert!(ann.expression.contains('4'));
    assert!(
        ann.expression.contains("3.000") || ann.expression.contains("3000"),
        "expression was: {}",
        ann.expression
    );
    assert_eq!(ann.error, None);

    let with_discount = "Compre 4 manzanas a 3000 pesos colombianos con 10% de descuento";
    let discount_result = annotate(with_discount);
    assert_eq!(discount_result.len(), 1);
    let discount_ann = &discount_result[0];
    assert_eq!(discount_ann.value, Some(10_800.0));
    assert_eq!(discount_ann.display, "$10.800 COP");
}

#[test]
fn evaluates_multi_word_assignment_and_updates_when_referenced_input_changes() {
    let source = "# Masa de pizza\n\nHarina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n";
    let result = annotate(source);
    let portion = result
        .iter()
        .find(|ann| ann.line == 6)
        .expect("expected annotation for Harina por porción");
    assert_eq!(portion.value, Some(0.3));

    let updated = source.replace("Porciones = 4", "Porciones = 6");
    let updated_result = annotate(&updated);
    let updated_portion = updated_result
        .iter()
        .find(|ann| ann.line == 6)
        .expect("expected annotation after edit");
    assert!(
        updated_portion
            .value
            .is_some_and(|v| (v - 0.2).abs() < 1e-12),
        "got {:?}",
        updated_portion.value
    );
}

#[test]
fn long_lines_and_prose_labels_still_get_their_result() {
    // Longer than the old 256-byte cut-off, with no punctuation in the label.
    let long = format!("Total de {} : 25 * 4 =", "gastos varios ".repeat(25));
    assert!(long.len() > 256);
    let result = annotate(&long);
    assert_eq!(result.len(), 1, "{long}");
    assert_eq!(result[0].value, Some(100.0));
    assert_eq!(result[0].expression, "25 * 4");

    // A formula that is itself longer than 256 bytes.
    let sum = format!("{} =", vec!["1"; 150].join(" + "));
    assert!(sum.len() > 256);
    assert_eq!(annotate(&sum)[0].value, Some(150.0));

    // A sentence with commas before the colon is a label too.
    let prose = "Este párrafo, bastante largo, termina con una cuenta: 25 * 4 =";
    let result = annotate(prose);
    assert_eq!(result.len(), 1, "{prose}");
    assert_eq!(result[0].value, Some(100.0));
    assert_eq!(&prose[result[0].source_bytes.clone()], "25 * 4");

    // Prose that merely mentions a number after a colon is still not a calculation.
    assert!(annotate("Nota, importante: 3 manzanas").is_empty());
    assert!(annotate("Llegamos a las 10:30, con 2 maletas").is_empty());
}

#[test]
fn deeply_nested_input_is_rejected_instead_of_overflowing_the_stack() {
    let parens = format!("{}1{} + 1 =", "(".repeat(100_000), ")".repeat(100_000));
    assert!(annotate(&parens).is_empty());
    let negations = format!("{}1 + 1 =", "-".repeat(100_000));
    assert!(annotate(&negations).is_empty());
    // Reasonable nesting keeps working.
    assert_eq!(annotate("((((2 + 3)))) * 2 =")[0].value, Some(10.0));
}

#[test]
fn labelled_formula_over_note_variables_gets_its_result() {
    let note = "total = 3060\ntravelers = 2\nPer person: total / travelers =";
    let rows = notes_eval::annotate(note);
    let last = rows.last().unwrap();
    assert_eq!(last.line, 2);
    assert_eq!(last.expression, "total / travelers");
    assert_eq!(last.display, "1530");
}
