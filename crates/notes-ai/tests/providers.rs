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
            ..Default::default()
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
        ..Default::default()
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
        (DesktopCli::Agy, "agy", Some("--disable-slash-commands")),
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
            if cli == DesktopCli::Agy {
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--output-format", "json"])
                );
                assert!(args.contains(&"--no-server".into()));
                let settings = args
                    .windows(2)
                    .find(|pair| pair[0] == "--settings")
                    .map(|pair| pair[1].clone())
                    .expect("AGY runs with lockdown settings");
                let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
                assert_eq!(settings["toolPermission"], "strict");
                let deny = settings["permissions"]["deny"].as_array().unwrap();
                for rule in ["command(*)", "write_file(*)", "read_file(*)", "mcp(*)"] {
                    assert!(deny.iter().any(|value| value == rule), "missing {rule}");
                }
            }
            if cli == DesktopCli::Codex {
                assert!(args.contains(&"--ephemeral".into()));
                assert!(args.contains(&"--no-subagents".into()));
                assert!(args.contains(&"--skip-git-repo-check".into()));
                assert!(args.contains(&"--json".into()));
                assert!(args.windows(2).any(|pair| pair == ["-c", "mcp_servers={}"]));
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["-c", "features.hooks=false"])
                );
            }
            if cli == DesktopCli::Claude {
                assert!(args.contains(&"--no-session-persistence".into()));
                assert!(args.contains(&"--disable-slash-commands".into()));
                assert!(args.contains(&"--strict-mcp-config".into()));
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--output-format", "stream-json"])
                );
                assert!(args.contains(&"--verbose".into()));
                assert!(
                    args.windows(2)
                        .any(|pair| pair[0] == "--system-prompt" && pair[1].contains("system"))
                );
            }
            if cli == DesktopCli::OpenCode {
                assert!(args.contains(&"--archived".into()));
                assert!(args.windows(2).any(|pair| pair == ["--format", "json"]));
            }
            if cli == DesktopCli::Grok {
                assert!(args.contains(&"--disable-web-search".into()));
            }
            assert!(args.windows(2).any(|args| args == ["--model", "demo"]));
            assert!(args.contains(&"--extra".into()));
            let prompt = args.last().unwrap();
            if cli == DesktopCli::Grok {
                assert!(prompt.starts_with("--single=system"));
            } else if cli == DesktopCli::Agy {
                assert_eq!(args[args.len() - 2], "-p");
            } else {
                assert_eq!(args[args.len() - 2], "--");
            }
            assert!(prompt.ends_with("$(printf unsafe)"));
            if cli == DesktopCli::Agy {
                Ok(r#"{"status":"SUCCESS","response":"answer"}"#.into())
            } else {
                Ok("answer".into())
            }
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

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_kills_the_child_when_cancelled() {
    use std::{
        fs, io,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    // A plain command (buffered output) and a Claude stream-json run (streaming loop) that
    // reports progress and then hangs, as a slow analysis does.
    for (name, args) in [
        ("sh-like", vec![]),
        (
            "claude",
            vec![
                "-p".to_owned(),
                "--output-format".into(),
                "stream-json".into(),
            ],
        ),
    ] {
        let dir =
            std::env::temp_dir().join(format!("dendrite-cancel-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = dir.join(name);
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nprintf '%s\\n' '{{\"type\":\"system\"}}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let cancel = CancelToken::default();
        let runner =
            ProcessRunner::with_timeout(Duration::from_secs(30)).with_cancel(Some(cancel.clone()));
        let program = script.to_str().unwrap().to_owned();
        let start = Instant::now();
        let worker = std::thread::spawn(move || runner.run(&program, &args));
        let pid = loop {
            let pid = fs::read_to_string(&pid_file).unwrap_or_default();
            if !pid.trim().is_empty() {
                break pid.trim().to_owned();
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{name}: child never started"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        cancel.cancel();
        let err = worker.join().unwrap().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted, "{name}");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{name}: cancel took {:?}",
            start.elapsed()
        );
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .status()
            .unwrap()
            .success();
        assert!(
            !alive,
            "{name}: CLI process {pid} still running after cancel"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn a_cancelled_token_never_starts_the_cli_and_drop_guards_cancel() {
    let cancel = CancelToken::default();
    drop(cancel.cancel_on_drop());
    assert!(cancel.is_cancelled(), "dropping the guard cancels");
    let err = ProcessRunner::default()
        .with_cancel(Some(cancel))
        .run("dendrite-binary-that-does-not-exist", &[])
        .unwrap_err();
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::Interrupted,
        "not NotFound: nothing was spawned"
    );
}

struct StatusTransport {
    calls: RefCell<Vec<HttpCall>>,
    responses: RefCell<std::collections::VecDeque<Result<Value, HttpError>>>,
}

impl StatusTransport {
    fn new(responses: impl IntoIterator<Item = Result<Value, HttpError>>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            responses: RefCell::new(responses.into_iter().collect()),
        }
    }
}

impl HttpTransport for &StatusTransport {
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError> {
        self.post_with_status(endpoint, headers, body)
            .map_err(Into::into)
    }

    fn post_with_status(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, HttpError> {
        self.calls.borrow_mut().push((
            endpoint.into(),
            headers
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            body.clone(),
        ));
        self.responses
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Err(HttpError::Other(AiError::InvalidResponse)))
    }
}

#[test]
fn cloud_fast_mode_applies_only_to_compatible_models_and_endpoints() {
    let openai_reply = json!({"choices":[{"message":{"content":"ok"}}]});
    for (model, expect_priority) in [
        ("gpt-6.2-sol", true),
        ("o4-mini", true),
        ("ft:gpt-4o:acme", false),
        ("demo", false),
    ] {
        let transport = Transport {
            response: openai_reply.clone(),
            ..Transport::default()
        };
        CloudByokProvider::new(
            CloudProviderKind::OpenAi,
            "https://api.openai.com/v1",
            model,
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
        let body = &transport.calls.borrow()[0].2;
        if expect_priority {
            assert_eq!(body["service_tier"], "priority", "model={model}");
        } else {
            assert!(body.get("service_tier").is_none(), "model={model}");
        }
    }

    // Disabled fast mode omits service_tier even for compatible models.
    let transport = Transport {
        response: openai_reply.clone(),
        ..Transport::default()
    };
    CloudByokProvider::new(
        CloudProviderKind::OpenAi,
        "https://api.openai.com/v1",
        "gpt-6.2-sol",
        "UNUSED",
        Some("test-key".into()),
        &transport,
    )
    .with_fast_mode(false)
    .complete(&request(TaskCategory::Suggestion))
    .unwrap();
    assert!(transport.calls.borrow()[0].2.get("service_tier").is_none());

    // Anthropic fast mode requires active supported models.
    let anthropic_reply = json!({"content":[{"type":"text","text":"ok"}]});
    for (model, expect_fast) in [
        ("claude-opus-5-5", true),
        ("claude-fable-5-2", true),
        ("claude-opus-5", true),
        ("claude-sonnet-5-5", false),
        ("claude-haiku-5-5", false),
        ("claude-opus-4-6", false),
    ] {
        let transport = Transport {
            response: anthropic_reply.clone(),
            ..Transport::default()
        };
        CloudByokProvider::new(
            CloudProviderKind::Anthropic,
            "https://api.anthropic.com/v1/messages",
            model,
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
        let (_, headers, body) = &transport.calls.borrow()[0];
        if expect_fast {
            assert_eq!(body["speed"], "fast", "model={model}");
            assert!(
                headers.contains(&("anthropic-beta".into(), "fast-mode-2026-02-01".into())),
                "model={model}"
            );
        } else {
            assert!(body.get("speed").is_none(), "model={model}");
            assert!(
                !headers.iter().any(|(k, _)| k == "anthropic-beta"),
                "model={model}"
            );
        }
    }

    let transport = Transport {
        response: anthropic_reply,
        ..Transport::default()
    };
    CloudByokProvider::new(
        CloudProviderKind::Anthropic,
        "https://api.anthropic.com/v1/messages",
        "claude-opus-5-5",
        "UNUSED",
        Some("test-key".into()),
        &transport,
    )
    .with_fast_mode(false)
    .complete(&request(TaskCategory::Suggestion))
    .unwrap();
    let (_, headers, body) = &transport.calls.borrow()[0];
    assert!(body.get("speed").is_none());
    assert!(!headers.iter().any(|(k, _)| k == "anthropic-beta"));

    // Gemini priority tier (base URL and full :generateContent URL).
    let gemini_reply = json!({"candidates":[{"content":{"parts":[{"text":"ok"}]}}]});
    for (endpoint, model, expect_priority) in [
        (
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-4-hydrogen",
            true,
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-3.8-flash",
            true,
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-hydrogen:generateContent",
            "",
            true,
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-4-argon",
            false,
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-3.7-flash",
            false,
        ),
    ] {
        let transport = Transport {
            response: gemini_reply.clone(),
            ..Transport::default()
        };
        CloudByokProvider::new(
            CloudProviderKind::Gemini,
            endpoint,
            model,
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
        let body = &transport.calls.borrow()[0].2;
        if expect_priority {
            assert_eq!(body["serviceTier"], "priority", "{endpoint} {model}");
        } else {
            assert!(body.get("serviceTier").is_none(), "{endpoint} {model}");
        }
    }

    let transport = Transport {
        response: gemini_reply,
        ..Transport::default()
    };
    CloudByokProvider::new(
        CloudProviderKind::Gemini,
        "https://generativelanguage.googleapis.com/v1beta",
        "gemini-4-hydrogen",
        "UNUSED",
        Some("test-key".into()),
        &transport,
    )
    .with_fast_mode(false)
    .complete(&request(TaskCategory::Suggestion))
    .unwrap();
    assert!(transport.calls.borrow()[0].2.get("serviceTier").is_none());

    // OpenAI-compatible endpoints only apply fast mode on known compatible hosts.
    for (endpoint, model, expect_priority) in [
        ("https://api.x.ai/v1", "grok-4.7", true),
        ("https://proxy.example.invalid/v1", "grok-4.7", false),
        ("https://api.openai.com/v1", "gpt-6.2-sol", true),
        ("https://api.x.ai/v1", "grok-imagine-image", false),
        (
            "https://api.openai.com@evil.invalid/v1",
            "gpt-6.2-sol",
            false,
        ),
    ] {
        let transport = Transport {
            response: openai_reply.clone(),
            ..Transport::default()
        };
        CloudByokProvider::new(
            CloudProviderKind::OpenAiCompatible,
            endpoint,
            model,
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
        let body = &transport.calls.borrow()[0].2;
        if expect_priority {
            assert_eq!(body["service_tier"], "priority", "{endpoint} {model}");
        } else {
            assert!(body.get("service_tier").is_none(), "{endpoint} {model}");
        }
    }
}

#[test]
fn ollama_fast_mode_sets_think_only_for_supported_models() {
    let reply = json!({"message":{"content":"ok"}});
    for (model, expected_think) in [
        ("qwen3:8b", Some(json!(false))),
        ("qwen3-coder:30b", Some(json!(false))),
        ("deepseek-r1:8b", Some(json!(false))),
        ("gpt-oss:20b", Some(json!("low"))),
        ("llama3.3", None),
        ("gemma3:12b", None),
        ("llama4:16x17b", None),
    ] {
        let transport = Transport {
            response: reply.clone(),
            ..Transport::default()
        };
        OllamaProvider::new("http://localhost:11434", model, true, &transport)
            .complete(&request(TaskCategory::Suggestion))
            .unwrap();
        assert_eq!(
            transport.calls.borrow()[0].2.get("think").cloned(),
            expected_think,
            "model={model}"
        );
    }

    let transport = Transport {
        response: reply,
        ..Transport::default()
    };
    OllamaProvider::new("http://localhost:11434", "qwen3:8b", true, &transport)
        .with_fast_mode(false)
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
    assert!(transport.calls.borrow()[0].2.get("think").is_none());
}

#[test]
fn http_providers_retry_once_on_fast_mode_rejection_only() {
    let openai_reply = json!({"choices":[{"message":{"content":"recovered"}}]});
    for status in [400, 403] {
        let transport =
            StatusTransport::new([Err(HttpError::Status(status)), Ok(openai_reply.clone())]);
        let res = CloudByokProvider::new(
            CloudProviderKind::OpenAi,
            "https://api.openai.com/v1",
            "gpt-6.2-sol",
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
        assert_eq!(res.text, "recovered");
        let calls = transport.calls.borrow();
        assert_eq!(calls.len(), 2, "status={status}");
        assert_eq!(calls[0].2["service_tier"], "priority");
        assert!(calls[1].2.get("service_tier").is_none());
    }

    for status in [401, 500] {
        let transport =
            StatusTransport::new([Err(HttpError::Status(status)), Ok(openai_reply.clone())]);
        let err = CloudByokProvider::new(
            CloudProviderKind::OpenAi,
            "https://api.openai.com/v1",
            "gpt-6.2-sol",
            "UNUSED",
            Some("test-key".into()),
            &transport,
        )
        .complete(&request(TaskCategory::Suggestion))
        .unwrap_err();
        assert_eq!(err, AiError::TransportFailed);
        assert_eq!(transport.calls.borrow().len(), 1, "status={status}");
    }

    let ollama_transport = StatusTransport::new([
        Err(HttpError::Status(400)),
        Ok(json!({"message":{"content":"recovered"}})),
    ]);
    let res = OllamaProvider::new(
        "http://localhost:11434",
        "qwen3:8b",
        true,
        &ollama_transport,
    )
    .complete(&request(TaskCategory::Suggestion))
    .unwrap();
    assert_eq!(res.text, "recovered");
    let calls = ollama_transport.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].2["think"], false);
    assert!(calls[1].2.get("think").is_none());
}

#[test]
fn router_forwards_fast_mode_setting_to_providers() {
    let make_config = |fast_mode: bool| AiRoutingConfig {
        routes: Default::default(),
        default_provider: Some(ProviderConfig::Ollama {
            endpoint: "http://localhost:11434".into(),
            model: "qwen3:8b".into(),
            enabled: true,
        }),
        fast_mode,
    };
    let reply = json!({"message":{"content":"ok"}});

    let on_transport = Transport {
        response: reply.clone(),
        ..Transport::default()
    };
    AiRouter::new(make_config(true), &on_transport)
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
    assert_eq!(on_transport.calls.borrow()[0].2["think"], false);

    let off_transport = Transport {
        response: reply,
        ..Transport::default()
    };
    AiRouter::new(make_config(false), &off_transport)
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
    assert!(off_transport.calls.borrow()[0].2.get("think").is_none());

    let cloud_reply = json!({"choices":[{"message":{"content":"ok"}}]});
    let cloud_cfg = |fast_mode: bool| AiRoutingConfig {
        routes: Default::default(),
        default_provider: Some(ProviderConfig::CloudByok {
            kind: CloudProviderKind::OpenAi,
            endpoint: "https://api.openai.com/v1".into(),
            model: "gpt-6.2-sol".into(),
            api_key_env: "UNUSED".into(),
            inline_api_key: Some("test-key".into()),
        }),
        fast_mode,
    };
    let cloud_on = Transport {
        response: cloud_reply.clone(),
        ..Transport::default()
    };
    AiRouter::new(cloud_cfg(true), &cloud_on)
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
    assert_eq!(cloud_on.calls.borrow()[0].2["service_tier"], "priority");

    let cloud_off = Transport {
        response: cloud_reply,
        ..Transport::default()
    };
    AiRouter::new(cloud_cfg(false), &cloud_off)
        .complete(&request(TaskCategory::Suggestion))
        .unwrap();
    assert!(cloud_off.calls.borrow()[0].2.get("service_tier").is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn desktop_cli_fast_mode_flags_overrides_and_rejection_fallback() {
    use std::io;

    let req = request(TaskCategory::ViewCompilation);

    // Codex enabled (compatible model and None)
    for model in [Some("gpt-6-luna".into()), None] {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(DesktopCli::Codex, model, vec![], runner)
            .complete(&req)
            .unwrap();
        let args = &calls.borrow()[0];
        assert!(
            args.windows(2)
                .any(|p| p == ["-c", r#"service_tier="fast""#])
        );
        assert!(
            args.windows(2)
                .any(|p| p == ["-c", "features.fast_mode=true"])
        );
    }

    // Codex disabled sets service_tier="default"
    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(DesktopCli::Codex, Some("gpt-6-luna".into()), vec![], runner)
            .with_fast_mode(false)
            .complete(&req)
            .unwrap();
        let args = &calls.borrow()[0];
        assert!(
            args.windows(2)
                .any(|p| p == ["-c", r#"service_tier="default""#])
        );
    }

    // Codex respects explicit service_tier in extra_args
    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(
            DesktopCli::Codex,
            Some("gpt-6-luna".into()),
            vec!["-c".into(), r#"service_tier="flex""#.into()],
            runner,
        )
        .complete(&req)
        .unwrap();
        let args = &calls.borrow()[0];
        assert!(
            !args
                .windows(2)
                .any(|p| p == ["-c", r#"service_tier="fast""#])
        );
        assert!(
            args.windows(2)
                .any(|p| p == ["-c", r#"service_tier="flex""#])
        );
    }

    // Codex retries once without fast-mode flags on rejection, not on TimedOut or NotFound
    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            let mut log = calls.borrow_mut();
            log.push(args.to_vec());
            if log.len() == 1 {
                Err(io::Error::other("service_tier fast not supported"))
            } else {
                Ok("fallback".into())
            }
        };
        let res =
            DesktopCliProvider::new(DesktopCli::Codex, Some("gpt-6-luna".into()), vec![], runner)
                .complete(&req)
                .unwrap();
        assert_eq!(res.text, "fallback");
        let log = calls.borrow();
        assert_eq!(log.len(), 2);
        assert!(!log[1].windows(2).any(|p| p[1].starts_with("service_tier=")));
    }

    for kind in [io::ErrorKind::TimedOut, io::ErrorKind::NotFound] {
        let count = RefCell::new(0usize);
        let runner = |_: &str, _: &[String]| {
            *count.borrow_mut() += 1;
            Err(io::Error::new(kind, "fast mode error text"))
        };
        assert!(
            DesktopCliProvider::new(DesktopCli::Codex, Some("gpt-6-luna".into()), vec![], runner)
                .complete(&req)
                .is_err()
        );
        assert_eq!(*count.borrow(), 1);
    }

    // Claude compatible vs incompatible, disabled, override, and fallback
    for model in [
        Some("claude-opus-5-5".into()),
        Some("claude-fable-5-2".into()),
        None,
    ] {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(DesktopCli::Claude, model, vec![], runner)
            .complete(&req)
            .unwrap();
        assert!(
            calls.borrow()[0]
                .windows(2)
                .any(|p| p == ["--settings", r#"{"fastMode":true}"#])
        );
    }

    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(
            DesktopCli::Claude,
            Some("claude-opus-5-5".into()),
            vec![],
            runner,
        )
        .with_fast_mode(false)
        .complete(&req)
        .unwrap();
        assert!(
            calls.borrow()[0]
                .windows(2)
                .any(|p| p == ["--settings", r#"{"fastMode":false}"#])
        );
    }

    for model in ["claude-sonnet-5-5", "claude-haiku-5-5"] {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(DesktopCli::Claude, Some(model.into()), vec![], runner)
            .complete(&req)
            .unwrap();
        assert!(!calls.borrow()[0].iter().any(|a| a == "--settings"));
    }

    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(
            DesktopCli::Claude,
            Some("claude-opus-5-5".into()),
            vec!["--settings".into(), r#"{"fastMode":false}"#.into()],
            runner,
        )
        .complete(&req)
        .unwrap();
        assert!(
            !calls.borrow()[0]
                .windows(2)
                .any(|p| p == ["--settings", r#"{"fastMode":true}"#])
        );
    }

    {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            let mut log = calls.borrow_mut();
            log.push(args.to_vec());
            if log.len() == 1 {
                Err(io::Error::other("fast mode requires extra usage credits"))
            } else {
                Ok("fallback".into())
            }
        };
        let res = DesktopCliProvider::new(
            DesktopCli::Claude,
            Some("claude-opus-5-5".into()),
            vec![],
            runner,
        )
        .complete(&req)
        .unwrap();
        assert_eq!(res.text, "fallback");
        let log = calls.borrow();
        assert_eq!(log.len(), 2);
        assert!(!log[1].iter().any(|a| a == "--settings"));
    }

    // Grok and OpenCode never inject fast-mode flags
    for cli in [DesktopCli::Grok, DesktopCli::OpenCode] {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(cli, Some("grok-4.7".into()), vec![], runner)
            .complete(&req)
            .unwrap();
        let args = &calls.borrow()[0];
        assert!(
            !args
                .iter()
                .any(|a| a.contains("fast") || a.contains("service_tier") || a == "--settings")
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn codex_json_output_extracts_agent_message_and_retries_turn_failed_fast_rejection() {
    let req = request(TaskCategory::ViewCompilation);

    let jsonl = concat!(
        r#"{"type":"thread.started","thread_id":"t-1"}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"i0","type":"error","message":"warning only"}}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"{\"ok\":true}"}}"#,
        "\n",
        r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}"#,
        "\n"
    );
    let runner = |_: &str, _: &[String]| Ok(jsonl.to_owned());
    let res = DesktopCliProvider::new(DesktopCli::Codex, Some("gpt-6-luna".into()), vec![], runner)
        .complete(&req)
        .unwrap();
    assert_eq!(res.text, r#"{"ok":true}"#);

    let calls = RefCell::new(Vec::<Vec<String>>::new());
    let retry_runner = |_: &str, args: &[String]| {
        let mut log = calls.borrow_mut();
        log.push(args.to_vec());
        if log.len() == 1 {
            Ok(concat!(
                r#"{"type":"turn.failed","error":{"message":"service_tier fast not supported"}}"#,
                "\n"
            )
            .to_owned())
        } else {
            Ok(concat!(
                r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"recovered"}}"#,
                "\n",
                r#"{"type":"turn.completed"}"#,
                "\n"
            )
            .to_owned())
        }
    };
    let res = DesktopCliProvider::new(
        DesktopCli::Codex,
        Some("gpt-6-luna".into()),
        vec![],
        retry_runner,
    )
    .complete(&req)
    .unwrap();
    assert_eq!(res.text, "recovered");
    let log = calls.borrow();
    assert_eq!(log.len(), 2);
    assert!(!log[1].windows(2).any(|p| p[1].starts_with("service_tier=")));

    let count = RefCell::new(0usize);
    let fatal_runner = |_: &str, _: &[String]| {
        *count.borrow_mut() += 1;
        Ok(concat!(
            r#"{"type":"turn.failed","error":{"message":"authentication expired"}}"#,
            "\n"
        )
        .to_owned())
    };
    let err = DesktopCliProvider::new(
        DesktopCli::Codex,
        Some("gpt-6-luna".into()),
        vec![],
        fatal_runner,
    )
    .complete(&req)
    .unwrap_err();
    assert_eq!(err, AiError::CliFailed("authentication expired".into()));
    assert_eq!(*count.borrow(), 1);
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_returns_immediately_on_codex_json_turn_completed() {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "dendrite-codex-early-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("codex");
    fs::write(
        &script,
        "#!/bin/sh\n\
         printf '%s\\n' '{\"type\":\"item.completed\",\"item\":{\"id\":\"1\",\"type\":\"agent_message\",\"text\":\"done\"}}'\n\
         printf '%s\\n' '{\"type\":\"turn.completed\"}'\n\
         sleep 5\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();

    let start = Instant::now();
    let result = ProcessRunner::with_timeout(Duration::from_secs(5))
        .run(script.to_str().unwrap(), &["exec".into(), "--json".into()]);
    let elapsed = start.elapsed();
    let _ = fs::remove_dir_all(&dir);

    let output = result.unwrap();
    assert!(output.contains("\"agent_message\""));
    assert!(
        elapsed < Duration::from_millis(1500),
        "expected early return before sleep 5, took {elapsed:?}"
    );
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn opencode_runs_with_isolated_minimal_home() {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "dendrite-opencode-iso-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("opencode");
    fs::write(
        &script,
        "#!/bin/sh\n\
         printf '%s\\n' \"{\\\"type\\\":\\\"text\\\",\\\"part\\\":{\\\"text\\\":\\\"HOME=$HOME XDG_CFG=$XDG_CONFIG_HOME XDG_DATA=$XDG_DATA_HOME CFG=$OPENCODE_CONFIG_DIR\\\"}}\"\n\
         printf '%s\\n' '{\"type\":\"step_finish\",\"part\":{\"reason\":\"stop\"}}'\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();

    let result = ProcessRunner::with_timeout(Duration::from_secs(5)).run(
        script.to_str().unwrap(),
        &["run".into(), "--format".into(), "json".into()],
    );
    let _ = fs::remove_dir_all(&dir);
    let output = result.unwrap();

    assert!(
        output.contains("dendrite-opencode-home"),
        "opencode must run with an isolated HOME, got: {output}"
    );
    let xdg_cfg = output
        .split("XDG_CFG=")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .expect("script must echo XDG_CONFIG_HOME");
    assert!(
        xdg_cfg.contains("dendrite-opencode-home")
            && (xdg_cfg.ends_with(".config") || xdg_cfg.ends_with("\\.config")),
        "XDG_CONFIG_HOME must point inside the isolated home: {xdg_cfg}"
    );
    let xdg_data = output
        .split("XDG_DATA=")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .expect("script must echo XDG_DATA_HOME");
    assert!(
        xdg_data.contains("dendrite-opencode-home")
            && (xdg_data.ends_with(".local/share") || xdg_data.ends_with(".local\\share")),
        "XDG_DATA_HOME must point inside the isolated home: {xdg_data}"
    );
    let cfg = output
        .split(" CFG=")
        .nth(1)
        .map(|rest| rest.split('"').next().unwrap_or_default())
        .expect("script must echo OPENCODE_CONFIG_DIR");
    let cfg_path = std::path::Path::new(cfg);
    assert!(
        cfg_path.ends_with(".config/opencode") || cfg_path.ends_with(".config\\opencode"),
        "OPENCODE_CONFIG_DIR must point inside the isolated home: {cfg}"
    );
    assert!(
        !cfg_path.join("skills").exists(),
        "isolated config must not carry user skills: {cfg}"
    );
    assert!(
        !cfg_path.join("opencode.jsonc").exists(),
        "isolated config must not carry the user config: {cfg}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn claude_and_opencode_json_output_extract_text_and_errors() {
    let req = request(TaskCategory::ViewCompilation);

    // Claude stream-json success
    let claude_jsonl = concat!(
        r#"{"type":"system","subtype":"init","session_id":"s-1"}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"result":"{\"ok\":true}"}"#,
        "\n"
    );
    let claude_res = DesktopCliProvider::new(
        DesktopCli::Claude,
        Some("claude-opus-5-5".into()),
        vec![],
        |_: &str, _: &[String]| Ok(claude_jsonl.to_owned()),
    )
    .complete(&req)
    .unwrap();
    assert_eq!(claude_res.text, r#"{"ok":true}"#);

    // Claude stream-json fast-mode error triggers single retry without --settings
    let claude_calls = RefCell::new(Vec::<Vec<String>>::new());
    let claude_retry = DesktopCliProvider::new(
        DesktopCli::Claude,
        Some("claude-opus-5-5".into()),
        vec![],
        |_: &str, args: &[String]| {
            let mut log = claude_calls.borrow_mut();
            log.push(args.to_vec());
            if log.len() == 1 {
                Ok(concat!(
                    r#"{"type":"result","subtype":"error","is_error":true,"result":"fastMode requires extra usage credits"}"#,
                    "\n"
                )
                .to_owned())
            } else {
                Ok(concat!(
                    r#"{"type":"result","subtype":"success","is_error":false,"result":"recovered"}"#,
                    "\n"
                )
                .to_owned())
            }
        },
    )
    .complete(&req)
    .unwrap();
    assert_eq!(claude_retry.text, "recovered");
    assert_eq!(claude_calls.borrow().len(), 2);
    assert!(!claude_calls.borrow()[1].iter().any(|a| a == "--settings"));

    // OpenCode JSONL concatenates text chunks and surfaces errors
    let opencode_jsonl = concat!(
        r#"{"type":"step_start","part":{"type":"step-start"}}"#,
        "\n",
        r#"{"type":"text","part":{"type":"text","text":"{\"ok\":"}}"#,
        "\n",
        r#"{"type":"text","part":{"type":"text","text":"true}"}}"#,
        "\n",
        r#"{"type":"step_finish","part":{"type":"step-finish","reason":"stop"}}"#,
        "\n"
    );
    let opencode_res = DesktopCliProvider::new(
        DesktopCli::OpenCode,
        Some("opencode/big-pickle".into()),
        vec![],
        |_: &str, _: &[String]| Ok(opencode_jsonl.to_owned()),
    )
    .complete(&req)
    .unwrap();
    assert_eq!(opencode_res.text, r#"{"ok":true}"#);

    let opencode_err = DesktopCliProvider::new(
        DesktopCli::OpenCode,
        Some("opencode/big-pickle".into()),
        vec![],
        |_: &str, _: &[String]| {
            Ok(concat!(
                r#"{"type":"error","error":{"type":"provider.free-limit","message":"Free usage limit reached"}}"#,
                "\n"
            )
            .to_owned())
        },
    )
    .complete(&req)
    .unwrap_err();
    assert_eq!(
        opencode_err,
        AiError::CliFailed("Free usage limit reached".into())
    );
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_returns_immediately_for_claude_and_opencode_json_streams() {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    for (name, args, lines) in [
        (
            "claude",
            vec!["-p".into(), "--output-format".into(), "stream-json".into()],
            "#!/bin/sh\n\
             printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"}'\n\
             sleep 5\n",
        ),
        (
            "opencode",
            vec!["run".into(), "--format".into(), "json".into()],
            "#!/bin/sh\n\
             printf '%s\\n' '{\"type\":\"text\",\"part\":{\"type\":\"text\",\"text\":\"done\"}}'\n\
             printf '%s\\n' '{\"type\":\"step_finish\",\"part\":{\"type\":\"step-finish\",\"reason\":\"stop\"}}'\n\
             sleep 5\n",
        ),
    ] {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dendrite-{name}-early-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join(name);
        fs::write(&script, lines).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let start = Instant::now();
        let result = ProcessRunner::with_timeout(Duration::from_secs(5))
            .run(script.to_str().unwrap(), &args);
        let elapsed = start.elapsed();
        let _ = fs::remove_dir_all(&dir);

        let output = result.unwrap();
        assert!(output.contains("done"), "{name}: {output}");
        assert!(
            elapsed < Duration::from_millis(1500),
            "{name} expected early return before sleep 5, took {elapsed:?}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn agy_user_settings_replace_lockdown_settings() {
    let runner = |_: &str, args: &[String]| {
        assert_eq!(
            args.iter()
                .filter(|arg| arg.as_str() == "--settings")
                .count(),
            1
        );
        assert!(args.windows(2).any(|pair| pair == ["--settings", "{}"]));
        Ok(r#"{"status":"SUCCESS","response":"answer"}"#.into())
    };
    let provider = DesktopCliProvider::new(
        DesktopCli::Agy,
        None,
        vec!["--settings".into(), "{}".into()],
        runner,
    );
    let request = request(TaskCategory::ViewCompilation);
    assert_eq!(provider.complete(&request).unwrap().text, "answer");
}

/// Finder-launched apps inherit a PATH without `~/.local/bin` & co.: a bare CLI name must
/// resolve through the published search path, which the child also receives as PATH.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn process_runner_resolves_bare_cli_names_on_the_published_search_path() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("dendrite-cli-path-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("dendrite-fake-cli");
    std::fs::write(&bin, "#!/bin/sh\nprintf '%s' \"$PATH\"\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // System dirs stay on the path so concurrent tests that spawn `sh` are unaffected.
    let search_path = format!("{}:/usr/bin:/bin", dir.display());
    notes_ai::set_cli_search_path(search_path.clone());
    let output = ProcessRunner::default().run("dendrite-fake-cli", &[]);
    std::fs::remove_dir_all(&dir).unwrap();

    assert_eq!(output.unwrap(), search_path);
}

#[test]
fn claude_background_analysis_lowers_effort_only_in_fast_mode() {
    let has_low_effort = |args: &[String]| args.windows(2).any(|p| p == ["--effort", "low"]);
    let run = |task: TaskCategory, fast: bool, extra: Vec<String>| {
        let calls = RefCell::new(Vec::<Vec<String>>::new());
        let runner = |_: &str, args: &[String]| {
            calls.borrow_mut().push(args.to_vec());
            Ok("ok".into())
        };
        DesktopCliProvider::new(
            DesktopCli::Claude,
            Some("claude-haiku-5-5".into()),
            extra,
            runner,
        )
        .with_fast_mode(fast)
        .complete(&request(task))
        .unwrap();
        calls.into_inner().remove(0)
    };
    // Proactive analysis runs in the background on every pause: reduced thinking keeps long
    // notes inside the CLI timeout, even for models without Claude's fast tier.
    assert!(has_low_effort(&run(TaskCategory::Suggestion, true, vec![])));
    // Explicit requests and fast mode off keep the CLI's default effort.
    assert!(!has_low_effort(&run(
        TaskCategory::ViewCompilation,
        true,
        vec![]
    )));
    assert!(!has_low_effort(&run(
        TaskCategory::Suggestion,
        false,
        vec![]
    )));
    // A user-chosen effort in extra args wins.
    let args = run(
        TaskCategory::Suggestion,
        true,
        vec!["--effort".into(), "high".into()],
    );
    assert_eq!(args.iter().filter(|a| *a == "--effort").count(), 1);
    assert!(args.windows(2).any(|p| p == ["--effort", "high"]));

    // A CLI too old to know `--effort` is retried without it.
    let calls = RefCell::new(Vec::<Vec<String>>::new());
    let runner = |_: &str, args: &[String]| {
        let mut log = calls.borrow_mut();
        log.push(args.to_vec());
        if log.len() == 1 {
            Err(std::io::Error::other("error: unknown option '--effort'"))
        } else {
            Ok("fallback".into())
        }
    };
    let res = DesktopCliProvider::new(
        DesktopCli::Claude,
        Some("claude-haiku-5-5".into()),
        vec![],
        runner,
    )
    .complete(&request(TaskCategory::Suggestion))
    .unwrap();
    assert_eq!(res.text, "fallback");
    let log = calls.borrow();
    assert_eq!(log.len(), 2);
    assert!(has_low_effort(&log[0]) && !has_low_effort(&log[1]));
}
