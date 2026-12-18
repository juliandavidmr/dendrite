use std::{
    io,
    process::{Command, ExitStatus, Stdio},
};

use crate::{AiError, AiProvider, AiRequest, AiResponse, DesktopCli, http::completion};

const MAX_STDERR_EXCERPT_CHARS: usize = 160;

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

pub struct ProcessRunner;

impl CommandRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[String]) -> io::Result<String> {
        let mut command = Command::new(program);
        if program == "opencode" {
            command.env("OPENCODE_PERMISSION", r#""deny""#);
        }
        let output = command.args(args).stdin(Stdio::null()).output()?;
        if !output.status.success() {
            return Err(format_cli_failure(output.status, &output.stderr));
        }
        String::from_utf8(output.stdout).map_err(io::Error::other)
    }
}

/// Runs an explicitly configured CLI. Extra arguments and the installed CLI's configuration are trusted.
pub struct DesktopCliProvider<R = ProcessRunner> {
    cli: DesktopCli,
    model: Option<String>,
    extra_args: Vec<String>,
    runner: R,
}

impl<R> DesktopCliProvider<R> {
    pub fn new(cli: DesktopCli, model: Option<String>, extra_args: Vec<String>, runner: R) -> Self {
        Self {
            cli,
            model,
            extra_args,
            runner,
        }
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
        let mut args: Vec<String> = flags.iter().map(|arg| (*arg).into()).collect();
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        args.extend(self.extra_args.iter().cloned());
        let prompt = format!("{}\n\n{}", request.system_with_hint(), request.user_prompt);
        if self.cli == DesktopCli::Grok {
            args.push(format!("--single={prompt}"));
        } else {
            args.extend(["--".into(), prompt]);
        }
        self.runner
            .run(program, &args)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    AiError::CliNotFound(self.cli)
                } else {
                    AiError::CliFailed
                }
            })
            .and_then(completion)
    }
}
