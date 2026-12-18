use notes_ai::{AiProvider, AiRoute, AiRouter, MockProvider};
use notes_domain::{DesktopCli, ProviderConfig, TaskCategory};

#[test]
fn routes_only_configured_operation_groups() {
    let mut router = AiRouter::default();
    assert!(router.route(TaskCategory::Suggestion).is_none());
    router.set(
        TaskCategory::ViewCompilation,
        AiRoute {
            provider: ProviderConfig::DesktopCli(DesktopCli::Codex),
            model: "specific-model".into(),
        },
    );
    let route = router.route(TaskCategory::ViewCompilation).unwrap();
    assert_eq!(route.model, "specific-model");
    assert!(router.route(TaskCategory::Suggestion).is_none());
    assert_eq!(
        MockProvider("compiled".into())
            .complete(&route.model, "note")
            .unwrap(),
        "compiled"
    );
}
