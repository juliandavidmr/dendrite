use notes_runner::{
    CodeLanguage, CodeRunner, ExecutionError, ExecutionTrigger, RunnerPolicy, extract_code_blocks,
};
use serde_json::json;

#[test]
fn extracts_only_supported_complete_fences_with_source_offsets() {
    let first = "````javascript sample\r\nconsole.log('✓');\r\n```\r\n````\r\n";
    let second = "~~~sh\nprintf done\n~~~~";
    let markdown = format!("é\n{first}{second}\n```bash\nunfinished");
    let blocks = extract_code_blocks(&markdown);
    assert_eq!(blocks.len(), 2);
    assert_eq!(&markdown[blocks[0].source_bytes.clone()], first);
    assert_eq!(blocks[0].line, 1);
    assert_eq!(blocks[0].language, CodeLanguage::JavaScript);
    assert_eq!(blocks[0].code, "console.log('✓');\r\n```\r\n");
    assert_eq!(blocks[1].language, CodeLanguage::Bash);
    assert_eq!(blocks[1].code, "printf done\n");
    assert_ne!(blocks[0].id, blocks[1].id);

    assert!(extract_code_blocks("````text\n```js\n1\n```\n````").is_empty());
}

fn run(
    language: &str,
    code: &str,
    policy: RunnerPolicy,
) -> Result<notes_runner::ExecutionOutput, ExecutionError> {
    let md = format!("```{language}\n{code}\n```");
    CodeRunner::execute(
        &extract_code_blocks(&md)[0],
        ExecutionTrigger::ManualUserClick,
        &policy,
    )
}

#[test]
fn all_background_triggers_are_rejected_before_language_policy() {
    for block in extract_code_blocks("```js\n1\n```\n```bash\ntrue\n```") {
        for trigger in [
            ExecutionTrigger::ReactiveUpdate,
            ExecutionTrigger::AiTriggered,
            ExecutionTrigger::AutoLoad,
        ] {
            assert_eq!(
                CodeRunner::execute(&block, trigger, &RunnerPolicy::default()),
                Err(ExecutionError::ManualTriggerRequired)
            );
        }
    }
}

#[test]
fn javascript_runs_local_code_and_returns_completion() {
    let output = run(
        "js",
        r#"
        function twice(n) { return n * 2; }
        let xs = [1, 2, 3];
        var total = 0;
        for (let i = 0; i < xs.length; i++) { total += twice(xs[i]); }
        while (total < 15) total++;
        const good = true;
        if (good && total === 15 || unknown()) console.log("sum", total);
        else console.log("wrong");
        [total, "done", !false];
    "#,
        RunnerPolicy::default(),
    )
    .unwrap();
    assert_eq!(output.stdout, "sum 15\n");
    assert_eq!(output.value, Some(json!([15.0, "done", true])));
    assert_eq!(output.exit_code, Some(0));
}

#[test]
fn javascript_rejects_host_calls_and_exhausts_fuel() {
    for script in [
        "while (true) {}",
        "for (;;) {}",
        "function f() { f(); } f();",
    ] {
        assert_eq!(
            run(
                "javascript",
                script,
                RunnerPolicy {
                    max_steps: 30,
                    ..RunnerPolicy::default()
                }
            ),
            Err(ExecutionError::StepLimitExceeded)
        );
    }
    for script in [
        "fetch('https://example.invalid')",
        "require('fs')",
        "process.exit(0)",
    ] {
        assert!(matches!(
            run("js", script, RunnerPolicy::default()),
            Err(ExecutionError::JavaScript(_))
        ));
    }
    assert_eq!(
        run(
            "js",
            "1",
            RunnerPolicy {
                allow_js: false,
                ..RunnerPolicy::default()
            }
        ),
        Err(ExecutionError::JavaScriptDisabled)
    );
    let output = run(
        "js",
        "console.log('ab✓');",
        RunnerPolicy {
            max_output_bytes: 3,
            ..RunnerPolicy::default()
        },
    )
    .unwrap();
    assert_eq!(output.stdout, "ab");
    assert!(output.truncated);
}

#[cfg(unix)]
#[test]
fn bash_requires_opt_in_and_captures_bounded_output() {
    assert_eq!(
        run("bash", "true", RunnerPolicy::default()),
        Err(ExecutionError::BashOptInRequired)
    );
    let output = run(
        "bash",
        "printf hello; printf world >&2; exit 7",
        RunnerPolicy {
            allow_bash_desktop: true,
            ..RunnerPolicy::default()
        },
    )
    .unwrap();
    assert_eq!(
        (&*output.stdout, &*output.stderr, output.exit_code),
        ("hello", "world", Some(7))
    );
    let output = run(
        "sh",
        "printf hello; printf world >&2",
        RunnerPolicy {
            allow_bash_desktop: true,
            max_output_bytes: 6,
            ..RunnerPolicy::default()
        },
    )
    .unwrap();
    assert_eq!(output.stdout.len() + output.stderr.len(), 6);
    assert!(output.truncated);
}

#[cfg(unix)]
#[test]
fn bash_timeout_does_not_wait_for_inherited_output_handles() {
    let start = std::time::Instant::now();
    let output = run(
        "bash",
        "printf ready; sleep 5 & wait",
        RunnerPolicy {
            allow_bash_desktop: true,
            timeout_ms: 100,
            ..RunnerPolicy::default()
        },
    )
    .unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(output.timed_out);
    assert_eq!(output.stdout, "ready");
    assert_eq!(output.exit_code, None);
}

#[test]
fn javascript_bounds_parse_eval_and_value_nesting() {
    let policy = RunnerPolicy::default();
    for source in [
        format!("{}1{}", "(".repeat(1000), ")".repeat(1000)),
        format!("{}1", "1+".repeat(1000)),
        "function f() { return f(); } f();".into(),
        "let a = []; while (true) { a = [a]; }".into(),
        "let a = 'x'; while (true) { a = a + a; }".into(),
    ] {
        assert!(matches!(
            run("js", &source, policy),
            Err(ExecutionError::JavaScript(_))
        ));
    }
}

#[cfg(unix)]
#[test]
fn bash_checks_deadline_while_discarding_excess_output() {
    let output = run(
        "bash",
        "while :; do printf 'abcdefghijk'; printf '0123456789' >&2; done",
        RunnerPolicy {
            allow_bash_desktop: true,
            timeout_ms: 100,
            max_output_bytes: 12,
            ..RunnerPolicy::default()
        },
    )
    .unwrap();
    assert!(output.timed_out);
    assert!(output.truncated);
    assert_eq!(output.stdout.len() + output.stderr.len(), 12);
}

#[cfg(target_arch = "wasm32")]
#[test]
fn web_rejects_bash_even_when_policy_allows_it() {
    for allow_bash_desktop in [false, true] {
        assert_eq!(
            run(
                "bash",
                "true",
                RunnerPolicy {
                    allow_bash_desktop,
                    ..RunnerPolicy::default()
                }
            ),
            Err(ExecutionError::UnsupportedOnWeb)
        );
    }
}
