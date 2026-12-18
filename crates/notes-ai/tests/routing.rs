use notes_ai::{AiProvider, AiRoute, AiRouter, MockProvider};
use notes_domain::{AiRoutingConfig, DesktopCli, ProviderConfig, TaskCategory};

#[test]
fn routes_only_configured_operation_groups() {
    let mut router = AiRouter::default();
    assert!(router.route(TaskCategory::Suggestion).is_none());
    router.set(
        TaskCategory::ViewCompilation,
        AiRoute {
            provider: ProviderConfig::DesktopCli {
                cli: DesktopCli::Codex,
                model: Some("specific-model".into()),
                extra_args: vec![],
            },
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

#[test]
fn domain_routes_prefer_the_task_provider_then_the_default() {
    let fallback = ProviderConfig::Ollama {
        endpoint: "http://localhost:11434".into(),
        model: "fallback".into(),
        enabled: true,
    };
    let specific = ProviderConfig::DesktopCli {
        cli: DesktopCli::Codex,
        model: None,
        extra_args: vec![],
    };
    let config = AiRoutingConfig {
        routes: [(TaskCategory::ViewRefinement, specific.clone())].into(),
        default_provider: Some(fallback.clone()),
    };
    assert_eq!(config.route(TaskCategory::ViewRefinement), Some(&specific));
    assert_eq!(
        config.route(TaskCategory::NoteDisambiguation),
        Some(&fallback)
    );
    assert_eq!(
        AiRoutingConfig::default().route(TaskCategory::Suggestion),
        None
    );
}
