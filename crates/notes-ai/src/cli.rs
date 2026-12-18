use std::{
    io,
    process::{Command, Stdio},
};

use crate::{AiError, AiProvider, AiRequest, AiResponse, DesktopCli, http::completion};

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
        let output = command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other("AI CLI returned an error"));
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
                &["exec", "--skip-git-repo-check", "--sandbox", "read-only"],
            ),
            DesktopCli::Grok => ("grok", &["--no-auto-update", "--sandbox", "read-only"]),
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
