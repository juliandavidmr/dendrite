use std::{
    io::{self, Read},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{
    AiError, AiProvider, AiRequest, AiResponse, DesktopCli, FastModeSupport, cli_fast_mode_support,
    http::completion,
};

const MAX_STDERR_EXCERPT_CHARS: usize = 160;
const DEFAULT_CLI_TIMEOUT: Duration = Duration::from_secs(30);
const CLI_POLL_INTERVAL: Duration = Duration::from_millis(25);

fn format_cli_failure(status: ExitStatus, stderr: &[u8]) -> io::Error {
    let single_line = String::from_utf8_lossy(stderr)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let excerpt: String = single_line.chars().take(MAX_STDERR_EXCERPT_CHARS).collect();
    if excerpt.is_empty() {
        io::Error::other(format!("AI CLI returned an error ({status})"))
    } else {
        io::Error::other(format!("AI CLI returned an error ({status}): {excerpt}"))
    }
}

pub trait CommandRunner {
    fn run(&self, program: &str, args: &[String]) -> io::Result<String>;
}

impl<F> CommandRunner for F
where
    F: Fn(&str, &[String]) -> io::Result<String>,
{
    fn run(&self, program: &str, args: &[String]) -> io::Result<String> {
        self(program, args)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ProcessRunner {
    timeout: Duration,
}

impl Default for ProcessRunner {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_CLI_TIMEOUT,
        }
    }
}

impl ProcessRunner {
    pub const fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl CommandRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[String]) -> io::Result<String> {
        let mut command = Command::new(program);
        if program == "opencode" {
            command.env("OPENCODE_PERMISSION", r#""deny""#);
        }
        if program == "codex" {
            command.current_dir(std::env::temp_dir());
        }
        let mut child = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let stdout_handle = child.stdout.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "AI CLI timed out"));
                }
                None => thread::sleep(CLI_POLL_INTERVAL),
            }
        };

        let stdout = stdout_handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let stderr = stderr_handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();

        if !status.success() {
            return Err(format_cli_failure(status, &stderr));
        }
        String::from_utf8(stdout).map_err(io::Error::other)
    }
}

fn extra_args_set_codex_service_tier(extra_args: &[String]) -> bool {
    extra_args.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "-c" | "--config")
            && pair[1].trim_start().starts_with("service_tier=")
    }) || extra_args.iter().any(|arg| {
        arg.strip_prefix("-c=")
            .or_else(|| arg.strip_prefix("--config="))
            .is_some_and(|value| value.trim_start().starts_with("service_tier="))
    })
}

fn extra_args_set_claude_settings(extra_args: &[String]) -> bool {
    extra_args
        .iter()
        .any(|arg| arg == "--settings" || arg.starts_with("--settings="))
}

fn is_fast_mode_cli_rejection(error: &io::Error) -> bool {
    if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::TimedOut) {
        return false;
    }
    let message = error.to_string().to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "fast",
        "service_tier",
        "service tier",
        "priority",
        "speed",
        "credit",
        "extra usage",
        "unsupported",
        "not supported",
        "incompatible",
        "unknown option",
        "unknown flag",
        "--settings",
        "invalid setting",
    ];
    MARKERS.iter().any(|marker| message.contains(marker))
}

/// Runs an explicitly configured CLI. Extra arguments and the installed CLI's configuration are trusted.
pub struct DesktopCliProvider<R = ProcessRunner> {
    cli: DesktopCli,
    model: Option<String>,
    extra_args: Vec<String>,
    fast_mode: bool,
    runner: R,
}

impl<R> DesktopCliProvider<R> {
    pub fn new(cli: DesktopCli, model: Option<String>, extra_args: Vec<String>, runner: R) -> Self {
        Self {
            cli,
            model,
            extra_args,
            fast_mode: true,
            runner,
        }
    }

    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }
}

impl<R: CommandRunner> AiProvider for DesktopCliProvider<R> {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        let (program, flags): (&str, &[&str]) = match self.cli {
            DesktopCli::Claude => ("claude", &["-p", "--tools", ""]),
            DesktopCli::Codex => (
                "codex",
                &[
                    "exec",
                    "--ephemeral",
                    "--no-subagents",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "-c",
                    "mcp_servers={}",
                    "-c",
                    "features.hooks=false",
                ],
            ),
            DesktopCli::Grok => (
                "grok",
                &[
                    "--no-auto-update",
                    "--disable-web-search",
                    "--sandbox",
                    "read-only",
                ],
            ),
            DesktopCli::OpenCode => ("opencode", &["run"]),
        };
        let support = cli_fast_mode_support(self.cli, self.model.as_deref());
        let codex_overridden = extra_args_set_codex_service_tier(&self.extra_args);
        let claude_overridden = extra_args_set_claude_settings(&self.extra_args);
        let prompt = format!("{}\n\n{}", request.system_with_hint(), request.user_prompt);
        let build_args = |fast_override: Option<bool>| {
            let mut args: Vec<String> = flags.iter().map(|arg| (*arg).into()).collect();
            if let Some(fast_enabled) = fast_override {
                match (self.cli, support) {
                    (DesktopCli::Codex, FastModeSupport::Supported(_)) if !codex_overridden => {
                        if fast_enabled {
                            args.extend([
                                "-c".into(),
                                r#"service_tier="fast""#.into(),
                                "-c".into(),
                                "features.fast_mode=true".into(),
                            ]);
                        } else {
                            args.extend(["-c".into(), r#"service_tier="default""#.into()]);
                        }
                    }
                    (DesktopCli::Claude, FastModeSupport::Supported(_)) if !claude_overridden => {
                        if fast_enabled {
                            args.extend(["--settings".into(), r#"{"fastMode":true}"#.into()]);
                        } else {
                            args.extend(["--settings".into(), r#"{"fastMode":false}"#.into()]);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(model) = &self.model {
                args.extend(["--model".into(), model.clone()]);
            }
            args.extend(self.extra_args.iter().cloned());
            if self.cli == DesktopCli::Grok {
                args.push(format!("--single={prompt}"));
            } else {
                args.extend(["--".into(), prompt.clone()]);
            }
            args
        };
        let injected_fast = self.fast_mode
            && matches!(support, FastModeSupport::Supported(_))
            && match self.cli {
                DesktopCli::Codex => !codex_overridden,
                DesktopCli::Claude => !claude_overridden,
                DesktopCli::Grok | DesktopCli::OpenCode => false,
            };
        let result = match self.runner.run(program, &build_args(Some(self.fast_mode))) {
            Err(error) if injected_fast && is_fast_mode_cli_rejection(&error) => {
                self.runner.run(program, &build_args(None))
            }
            other => other,
        };
        result
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    AiError::CliNotFound(self.cli)
                } else {
                    AiError::CliFailed(error.to_string())
                }
            })
            .and_then(completion)
    }
}
