use notes_ai::{AiProvider, AiRequest, AiRouter, MockProvider};
use notes_domain::{AiRoutingConfig, DesktopCli, ProviderConfig, TaskCategory};

#[test]
fn routes_only_configured_operation_groups() {
    let router = AiRouter::default();
    assert!(router.route(TaskCategory::Suggestion).is_none());
    let specific = ProviderConfig::DesktopCli {
        cli: DesktopCli::Codex,
        model: Some("specific-model".into()),
        extra_args: vec![],
    };
    let router = AiRouter::new(
        AiRoutingConfig {
            routes: [(TaskCategory::ViewCompilation, specific.clone())].into(),
            default_provider: None,
            ..Default::default()
        },
        notes_ai::CurlTransport,
    );
    assert_eq!(router.route(TaskCategory::ViewCompilation), Some(&specific));
    assert!(router.route(TaskCategory::Suggestion).is_none());
    let request = AiRequest {
        task: TaskCategory::ViewCompilation,
        system_prompt: String::new(),
        user_prompt: "note".into(),
        json_schema_hint: None,
    };
    assert_eq!(
        MockProvider("compiled".into())
            .complete(&request)
            .unwrap()
            .text,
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
        ..Default::default()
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

#[test]
fn fast_mode_defaults_to_true_for_new_and_legacy_configs() {
    assert!(AiRoutingConfig::default().fast_mode);

    let legacy: AiRoutingConfig =
        serde_json::from_str(r#"{"routes":{},"default_provider":null}"#).unwrap();
    assert!(legacy.fast_mode);

    let disabled: AiRoutingConfig =
        serde_json::from_str(r#"{"routes":{},"default_provider":null,"fast_mode":false}"#).unwrap();
    assert!(!disabled.fast_mode);
}
