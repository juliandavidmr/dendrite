use std::cell::RefCell;

use notes_ai::*;
use serde_json::{Value, json};

fn request(task: TaskCategory) -> AiRequest {
    AiRequest {
        task,
        system_prompt: "system".into(),
        user_prompt: "user".into(),
        json_schema_hint: Some("schema".into()),
    }
}

type HttpCall = (String, Vec<(String, String)>, Value);

#[derive(Default)]
struct Transport {
    calls: RefCell<Vec<HttpCall>>,
    response: Value,
}

impl HttpTransport for &Transport {
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError> {
        self.calls.borrow_mut().push((
            endpoint.into(),
            headers
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            body.clone(),
        ));
        Ok(self.response.clone())
    }
}

#[test]
fn cloud_adapters_send_vendor_formats_and_extract_text() {
    for (kind, path, key, reply) in [
        (
            CloudProviderKind::OpenAi,
            "chat/completions",
            "Authorization",
            json!({"choices":[{"message":{"content":"answer"}}]}),
        ),
        (
            CloudProviderKind::OpenAiCompatible,
            "chat/completions",
            "Authorization",
            json!({"choices":[{"message":{"content":"answer"}}]}),
        ),
        (
            CloudProviderKind::Anthropic,
            "messages",
            "x-api-key",
            json!({"content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"answer"}]}),
        ),
        (
            CloudProviderKind::Gemini,
            "models/demo:generateContent",
            "x-goog-api-key",
            json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"private"},{"text":"answer"}]}}]}),
        ),
    ] {
        let transport = Transport {
            response: reply,
            ..Transport::default()
        };
        let provider = CloudByokProvider::new(
            kind,
            "https://example.invalid/v1",
            "demo",
            "NOTES_TEST_UNUSED",
            Some("test-key".into()),
            &transport,
        );
        assert_eq!(
            provider
                .complete(&request(TaskCategory::Suggestion))
                .unwrap()
                .text,
            "answer"
        );
        let calls = transport.calls.borrow();
        let (endpoint, headers, body) = &calls[0];
        assert_eq!(*endpoint, format!("https://example.invalid/v1/{path}"));
        let value = if key == "Authorization" {
            "Bearer test-key"
        } else {
            "test-key"
        };
        assert!(headers.contains(&(key.into(), value.into())));
        match kind {
            CloudProviderKind::OpenAi | CloudProviderKind::OpenAiCompatible => {
                assert_eq!(body["messages"][0]["role"], "system");
                assert_eq!(body["messages"][1]["content"], "user");
            }
            CloudProviderKind::Anthropic => {
                assert!(body["max_tokens"].as_u64().unwrap() > 0);
                assert_eq!(body["messages"][0]["content"], "user");
            }
            CloudProviderKind::Gemini => {
                assert_eq!(body["contents"][0]["parts"][0]["text"], "user")
            }
        }
        assert!(body.to_string().contains("schema"));
        assert!(!body.to_string().contains("test-key"));
    }
}

#[test]
fn cloud_rejects_cleartext_and_missing_credentials_before_transport() {
    let transport = Transport::default();
    let request = request(TaskCategory::Suggestion);
    for (url, key, error) in [
        (
            "http://example.invalid/v1",
            Some("test-key".into()),
            AiError::InvalidEndpoint,
        ),
        ("https://example.invalid/v1", None, AiError::MissingApiKey),
    ] {
        let provider =
            CloudByokProvider::new(CloudProviderKind::OpenAi, url, "demo", "", key, &transport);
        assert_eq!(provider.complete(&request), Err(error));
    }
    assert!(transport.calls.borrow().is_empty());
}

#[test]
fn ollama_does_not_contact_transport_until_enabled() {
    let transport = Transport {
        response: json!({"message":{"content":"local"}}),
        ..Transport::default()
    };
    assert_eq!(
        OllamaProvider::new("http://localhost:11434", "demo", false, &transport)
            .complete(&request(TaskCategory::Suggestion)),
        Err(AiError::ProviderDisabled)
    );
    assert!(transport.calls.borrow().is_empty());
    let config: ProviderConfig = serde_json::from_value(
        json!({"Ollama":{"endpoint":"http://localhost:11434","model":"demo"}}),
    )
    .unwrap();
    let router = AiRouter::new(
        AiRoutingConfig {
            routes: Default::default(),
            default_provider: Some(config),
        },
        &transport,
    );
    assert_eq!(
        router.complete(&request(TaskCategory::Suggestion)),
        Err(AiError::ProviderDisabled)
    );
    assert!(transport.calls.borrow().is_empty());
    assert_eq!(
        OllamaProvider::new("http://localhost:11434/", "demo", true, &transport)
            .complete(&request(TaskCategory::Suggestion))
            .unwrap()
            .text,
        "local"
    );
    let calls = transport.calls.borrow();
    assert_eq!(calls[0].0, "http://localhost:11434/api/chat");
    assert_eq!(calls[0].2["stream"], false);
}

#[test]
fn router_uses_each_operation_override_or_the_default() {
    let transport = Transport {
        response: json!({"message":{"content":"local"}}),
        ..Transport::default()
    };
    let categories = [
        TaskCategory::Suggestion,
        TaskCategory::ViewCompilation,
        TaskCategory::DriftRecompilation,
        TaskCategory::ViewRefinement,
        TaskCategory::NoteDisambiguation,
    ];
    let config = |label: &str| ProviderConfig::Ollama {
        endpoint: format!("http://localhost/{label}"),
        model: label.into(),
        enabled: true,
    };
    let mut routing = AiRoutingConfig {
        routes: Default::default(),
        default_provider: Some(config("default")),
    };
    for (i, task) in categories[..4].iter().enumerate() {
        routing.routes.insert(*task, config(&i.to_string()));
    }
    let router = AiRouter::new(routing, &transport);
    for task in categories {
        router.complete(&request(task)).unwrap();
    }
    let calls = transport.calls.borrow();
    assert_eq!(
        calls
            .iter()
            .map(|call| call.2["model"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["0", "1", "2", "3", "default"]
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn desktop_cli_uses_literal_arguments_and_identifies_missing_binary() {
    use std::io;
    for (cli, binary, first) in [
        (DesktopCli::Claude, "claude", Some("-p")),
        (DesktopCli::Codex, "codex", Some("exec")),
        (DesktopCli::OpenCode, "opencode", Some("run")),
        (DesktopCli::Grok, "grok", Some("--no-auto-update")),
    ] {
        let runner = |program: &str, args: &[String]| {
            assert_eq!(program, binary);
            if let Some(first) = first {
                assert_eq!(args[0], first);
            }
            if cli == DesktopCli::Codex {
                assert!(args.contains(&"--ephemeral".into()));
                assert!(args.contains(&"--no-subagents".into()));
                assert!(args.contains(&"--skip-git-repo-check".into()));
                assert!(args.windows(2).any(|pair| pair == ["-c", "mcp_servers={}"]));
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["-c", "features.hooks=false"])
                );
            }
            if cli == DesktopCli::Grok {
                assert!(args.contains(&"--disable-web-search".into()));
            }
            assert!(args.windows(2).any(|args| args == ["--model", "demo"]));
            assert!(args.contains(&"--extra".into()));
            let prompt = args.last().unwrap();
            if cli == DesktopCli::Grok {
                assert!(prompt.starts_with("--single=system"));
            } else {
                assert_eq!(args[args.len() - 2], "--");
            }
            assert!(prompt.ends_with("$(printf unsafe)"));
            Ok("answer".into())
        };
        let mut request = request(TaskCategory::ViewCompilation);
        request.user_prompt = "$(printf unsafe)".into();
        let provider =
            DesktopCliProvider::new(cli, Some("demo".into()), vec!["--extra".into()], runner);
        assert_eq!(provider.complete(&request).unwrap().text, "answer");
        let missing = |_: &str, _: &[String]| Err(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(
            DesktopCliProvider::new(cli, None, vec![], missing).complete(&request),
            Err(AiError::CliNotFound(cli))
        );
        let failed = |_: &str, _: &[String]| Err(io::Error::other("AI CLI timed out"));
        let err = DesktopCliProvider::new(cli, None, vec![], failed)
            .complete(&request)
            .unwrap_err();
        assert_eq!(err, AiError::CliFailed("AI CLI timed out".into()));
        assert_eq!(err.to_string(), "AI CLI failed: AI CLI timed out");
    }
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_includes_concise_single_line_stderr_excerpt_on_failure() {
    let long_err = format!("  line one\n  line two {}  ", "x".repeat(220));
    let err = ProcessRunner::default()
        .run(
            "sh",
            &[
                "-c".into(),
                format!("printf '%s' \"{long_err}\" >&2; exit 2"),
            ],
        )
        .unwrap_err();
    let message = err.to_string();
    assert!(!message.contains('\n'));
    assert!(message.contains("line one line two"));
    let (_, excerpt) = message.split_once("): ").expect("excerpt after status");
    assert_eq!(excerpt.chars().count(), 160);
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_times_out_and_kills_stalled_child() {
    use std::{
        io,
        time::{Duration, Instant},
    };

    let start = Instant::now();
    let err = ProcessRunner::with_timeout(Duration::from_millis(150))
        .run("sh", &["-c".into(), "sleep 5".into()])
        .unwrap_err();
    let elapsed = start.elapsed();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(
        elapsed < Duration::from_secs(1),
        "timed out too slowly: {elapsed:?}"
    );
}
