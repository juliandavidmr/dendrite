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
