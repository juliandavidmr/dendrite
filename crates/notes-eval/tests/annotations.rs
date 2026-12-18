use notes_eval::annotate;

#[test]
fn extracts_arithmetic_without_mutating_markdown() {
    let source = "Café\n  (2 + 3) * -4 =  \r\n10 / 0 =\n2026-12-17\n2 + 3";
    let annotations = annotate(source);
    assert_eq!(annotations.len(), 1);
    assert_eq!(&source[annotations[0].source_bytes.clone()], "(2 + 3) * -4");
    assert_eq!(annotations[0].line, 1);
    assert_eq!(annotations[0].expression, "(2 + 3) * -4");
    assert_eq!(annotations[0].display, "-20");
    assert_eq!(annotations[0].value, Some(-20.0));
    assert_eq!(annotations[0].error, None);
}
