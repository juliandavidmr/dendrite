use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{RwLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use crate::{
    AiError, AiProvider, AiRequest, AiResponse, CancelToken, DesktopCli, FastModeSupport,
    TaskCategory, cli_fast_mode_support, http::completion,
};

const MAX_STDERR_EXCERPT_CHARS: usize = 160;
const DEFAULT_CLI_TIMEOUT: Duration = Duration::from_secs(30);
/// OpenCode's free models answer far slower than paid CLIs: measured with the
/// app's realistic ~7.6k-char compiler prompt, time to step_finish was 21s
/// (big-pickle), 22s (mimo-v2.6-flash-free) and 100s
/// (nemotron-3.5-lightning-free), so the 30s default killed healthy runs with
/// "AI CLI timed out". Early completion still returns at step_finish; this
/// budget only caps truly stalled runs.
const OPENCODE_CLI_TIMEOUT: Duration = Duration::from_secs(300);
const CLI_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// Prompts up to this size get the plain timeout; the measured 250-block note sends ~31 KB.
const CLI_TIMEOUT_FREE_PROMPT_BYTES: usize = 16 * 1024;
/// Extra time per KiB of prompt beyond the free size: long notes take longer to read and to
/// reason about, so a fixed cap killed healthy runs on them.
const CLI_TIMEOUT_PER_EXTRA_KIB: Duration = Duration::from_secs(1);
/// Upper bound for the size allowance, so a stalled run on a huge prompt still ends.
const CLI_TIMEOUT_MAX_ALLOWANCE: Duration = Duration::from_secs(90);
const MINIMAL_CODEX_INSTRUCTIONS: &str = "You are Dendrite's reactive view compiler. Never call tools, shell commands, or MCP servers. Output ONLY valid JSON.\n";

/// Search path for desktop CLI binaries. Apps launched from Finder/Dock inherit a minimal
/// PATH (`/usr/bin:/bin:/usr/sbin:/sbin`), so a bare `claude` spawn fails even when the
/// CLI is installed; the desktop app publishes the login-shell PATH here.
static CLI_SEARCH_PATH: RwLock<Option<String>> = RwLock::new(None);

/// Sets the PATH used to locate and run desktop CLIs (and the tools they spawn, e.g. `node`).
pub fn set_cli_search_path(path: impl Into<String>) {
    let path = path.into();
    if let Ok(mut slot) = CLI_SEARCH_PATH.write() {
        *slot = (!path.is_empty()).then_some(path);
    }
}

fn cli_search_path() -> Option<String> {
    CLI_SEARCH_PATH.read().ok().and_then(|slot| slot.clone())
}

/// Absolute path of a bare `program` name on `search_path`, if an executable exists there.
fn resolve_program(program: &str, search_path: &str) -> Option<PathBuf> {
    if program.contains(std::path::MAIN_SEPARATOR) {
        return None;
    }
    std::env::split_paths(search_path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

enum StdoutDone {
    Early(Vec<u8>),
    Eof(Vec<u8>),
}

fn is_program_name(program: &str, expected: &str) -> bool {
    Path::new(program).file_name().and_then(|s| s.to_str()) == Some(expected)
}

fn has_custom_codex_config(config_toml: &str) -> bool {
    for raw_line in config_toml.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("[model_providers.") {
            return true;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase();
            if (key == "model_provider" && value != "openai")
                || key == "chatgpt_base_url"
                || key == "openai_base_url"
                || (key == "cli_auth_credentials_store" && value == "keyring")
            {
                return true;
            }
        }
    }
    false
}

fn sanitized_user_tag() -> String {
    let raw = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let tag: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    if tag.is_empty() { "user".into() } else { tag }
}

fn source_codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".codex"))
        })
}

fn write_if_changed(path: &Path, content: &str) -> io::Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    fs::write(path, content)
}

#[cfg(unix)]
fn sync_symlink(link_path: &Path, target: &Path) -> io::Result<()> {
    if fs::read_link(link_path).ok().as_deref() == Some(target) {
        return Ok(());
    }
    if fs::symlink_metadata(link_path).is_ok() {
        fs::remove_file(link_path)?;
    }
    std::os::unix::fs::symlink(target, link_path)
}

/// Builds a minimal HOME for OpenCode so the user's skills, plugins and config
/// are not loaded into the compiler run. Real auth data is linked when present.
fn prepare_isolated_opencode_home() -> Option<(PathBuf, PathBuf, PathBuf, PathBuf)> {
    let home =
        std::env::temp_dir().join(format!("dendrite-opencode-home-{}", sanitized_user_tag()));
    let config_home = home.join(".config");
    let config = config_home.join("opencode");
    let data_home = home.join(".local").join("share");
    let data = data_home.join("opencode");
    fs::create_dir_all(&config).ok()?;
    fs::create_dir_all(&data).ok()?;
    #[cfg(unix)]
    {
        let auth_src = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(|xdg| PathBuf::from(xdg).join("opencode").join("auth.json"))
            .filter(|p| p.is_file())
            .or_else(|| {
                std::env::var_os("HOME").map(|real_home| {
                    PathBuf::from(real_home)
                        .join(".local")
                        .join("share")
                        .join("opencode")
                        .join("auth.json")
                })
            });
        if let Some(auth_src) = auth_src
            && auth_src.is_file()
        {
            let auth_dst = data.join("auth.json");
            let _ = sync_symlink(&auth_dst, &auth_src);
        }
    }
    Some((home, config_home, config, data_home))
}

/// Session-only AGY settings that deny every built-in tool family and MCP call.
/// `toolPermission = strict` plus explicit deny rules makes print mode fail each
/// tool call with "Matches user-configured deny rule" instead of executing it.
const AGY_LOCKDOWN_SETTINGS: &str = r#"{"toolPermission":"strict","permissions":{"allow":[],"ask":[],"deny":["command(*)","write_file(*)","read_file(*)","read_url(*)","search_web(*)","mcp(*)"]}}"#;

/// Builds a minimal HOME for AGY so `~/.gemini` (MCP servers, skills, hooks,
/// plugins, settings) is not loaded into the compiler run. AGY keeps its OAuth
/// token in the macOS login keychain, which is resolved through
/// `$HOME/Library/Keychains`, so only that directory is linked. Other platforms
/// keep the real HOME (keyring location unverified) and rely on
/// [`AGY_LOCKDOWN_SETTINGS`] alone.
fn prepare_isolated_agy_home() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::DirBuilderExt;
        let real_keychains = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| PathBuf::from(home).join("Library").join("Keychains"))
            .filter(|p| p.is_dir())?;
        let home = std::env::temp_dir().join(format!("dendrite-agy-home-{}", sanitized_user_tag()));
        let library = home.join("Library");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&library)
            .ok()?;
        sync_symlink(&library.join("Keychains"), &real_keychains).ok()?;
        Some(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Environment switches that keep Grok from importing Claude/Cursor skills,
/// rules, agents, MCP servers and hooks, and from using its own write, web
/// fetch, subagent and memory features. Unknown variables are ignored by older
/// Grok builds, so these are safe to set unconditionally.
const GROK_LOCKDOWN_ENV: &[(&str, &str)] = &[
    ("GROK_CLAUDE_SKILLS_ENABLED", "0"),
    ("GROK_CURSOR_SKILLS_ENABLED", "0"),
    ("GROK_CLAUDE_MCPS_ENABLED", "0"),
    ("GROK_CURSOR_MCPS_ENABLED", "0"),
    ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
    ("GROK_CURSOR_HOOKS_ENABLED", "0"),
    ("GROK_WEB_FETCH", "0"),
    ("GROK_WRITE_FILE", "0"),
    ("GROK_SUBAGENTS", "0"),
    ("GROK_MEMORY", "0"),
];

const ISOLATED_GROK_CONFIG: &str = "[cli]\n\
auto_update = false\n\
\n\
[permission]\n\
rules = [{ action = \"deny\", tool = \"any\" }]\n\
\n\
[features]\n\
web_fetch = false\n\
write_file = false\n\
lsp_tools = false\n\
\n\
[subagents]\n\
enabled = false\n\
\n\
[memory]\n\
enabled = false\n\
\n\
[compat.claude]\n\
skills = false\n\
rules = false\n\
agents = false\n\
mcps = false\n\
hooks = false\n\
\n\
[compat.cursor]\n\
skills = false\n\
rules = false\n\
agents = false\n\
mcps = false\n\
hooks = false\n";

/// Entries of the real `GROK_HOME` that carry user customizations (config, MCP,
/// skills, plugins, hooks, rules, memory) or per-run state and must not be
/// linked into the isolated home. Everything else — notably the unpublished
/// auth/credential files — is linked so the user's login keeps working.
const GROK_HOME_EXCLUDED: &[&str] = &[
    "config.toml",
    "mcp_credentials.json",
    "skills",
    "plugins",
    "hooks",
    "hooks-paths",
    "commands",
    "agents",
    "rules",
    "AGENTS.md",
    "memory",
    "memories",
    "sandbox.toml",
    "trusted_folders.toml",
    "sessions",
    "logs",
    "worktrees",
];

fn source_grok_home() -> Option<PathBuf> {
    std::env::var_os("GROK_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".grok"))
        })
}

/// Builds a `GROK_HOME` with a locked-down `config.toml` (deny every tool, no
/// compat imports) while linking the real home's remaining entries for auth.
fn prepare_isolated_grok_home() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let isolated_dir =
            std::env::temp_dir().join(format!("dendrite-grok-home-{}", sanitized_user_tag()));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&isolated_dir)
            .ok()?;
        if let Some(source) = source_grok_home()
            && source != isolated_dir
            && let Ok(entries) = fs::read_dir(&source)
        {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name
                    .to_str()
                    .is_some_and(|name| GROK_HOME_EXCLUDED.contains(&name))
                {
                    continue;
                }
                let _ = sync_symlink(&isolated_dir.join(&name), &entry.path());
            }
        }
        write_if_changed(&isolated_dir.join("config.toml"), ISOLATED_GROK_CONFIG).ok()?;
        Some(isolated_dir)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn prepare_isolated_codex_home() -> Option<PathBuf> {
    let source = source_codex_home();
    if let Some(config_path) = source.as_ref().map(|d| d.join("config.toml"))
        && let Ok(text) = fs::read_to_string(config_path)
        && has_custom_codex_config(&text)
    {
        return None;
    }
    let auth_file = source
        .as_ref()
        .map(|d| d.join("auth.json"))
        .filter(|p| p.is_file());
    let has_api_key = std::env::var_os("OPENAI_API_KEY").is_some_and(|v| !v.is_empty());
    if auth_file.is_none() && !has_api_key {
        return None;
    }
    #[cfg(not(unix))]
    if !has_api_key {
        return None;
    }
    let isolated_dir =
        std::env::temp_dir().join(format!("dendrite-codex-home-{}", sanitized_user_tag()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&isolated_dir)
            .ok()?;
        if let Some(auth_src) = &auth_file {
            sync_symlink(&isolated_dir.join("auth.json"), auth_src).ok()?;
        }
        if let Some(cache_src) = source
            .as_ref()
            .map(|d| d.join("models_cache.json"))
            .filter(|p| p.is_file())
        {
            let _ = sync_symlink(&isolated_dir.join("models_cache.json"), &cache_src);
        }
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(&isolated_dir).ok()?;
    }
    let instructions_path = isolated_dir.join("instructions.md");
    write_if_changed(&instructions_path, MINIMAL_CODEX_INSTRUCTIONS).ok()?;
    let escaped_instructions = instructions_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let config = format!(
        "approval_policy = \"never\"\n\
         project_doc_max_bytes = 0\n\
         web_search = \"disabled\"\n\
         model_instructions_file = \"{escaped_instructions}\"\n\
         \n\
         [mcp_servers]\n\
         \n\
         [features]\n\
         hooks = false\n\
         multi_agent_v2 = false\n\
         plugins = false\n\
         apps = false\n\
         memories = false\n\
         browser_use = false\n\
         view_image = false\n\
         shell_tool = false\n\
         unified_exec = false\n\
         sleep_tool = false\n\
         image_generation = false\n\
         tool_suggest = false\n"
    );
    write_if_changed(&isolated_dir.join("config.toml"), &config).ok()?;
    Some(isolated_dir)
}

fn is_early_completion_event(cli_name: &str, val: &serde_json::Value, saw_text: &mut bool) -> bool {
    match cli_name {
        "codex" => {
            if val["type"] == "item.completed"
                && val["item"]["type"] == "agent_message"
                && val["item"]["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
            {
                *saw_text = true;
            }
            val["type"] == "turn.completed" && *saw_text
        }
        "claude" => {
            val["type"] == "result"
                && val["is_error"] != true
                && val["result"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
        }
        "opencode" => {
            if val["type"] == "text"
                && val["part"]["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
            {
                *saw_text = true;
            }
            val["type"] == "step_finish" && val["part"]["reason"] == "stop" && *saw_text
        }
        _ => false,
    }
}

fn extract_claude_json_output(raw: &str) -> io::Result<String> {
    let mut saw_event = false;
    let mut result_text: Option<String> = None;
    let mut error_message: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(event_type) = value.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        saw_event = true;
        if event_type == "result" {
            if value["is_error"] == true {
                error_message = value["result"]
                    .as_str()
                    .or_else(|| value["error"].as_str())
                    .map(ToOwned::to_owned)
                    .or_else(|| Some("Claude run failed".into()));
            } else if let Some(text) = value["result"].as_str() {
                result_text = Some(text.to_owned());
            }
        }
    }
    if let Some(text) = result_text {
        Ok(text)
    } else if let Some(err) = error_message {
        Err(io::Error::other(err))
    } else if saw_event {
        Ok(String::new())
    } else {
        Ok(raw.to_owned())
    }
}

fn extract_opencode_json_output(raw: &str) -> io::Result<String> {
    let mut saw_event = false;
    let mut text = String::new();
    let mut error_message: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(event_type) = value.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        saw_event = true;
        match event_type {
            "text" => {
                if let Some(chunk) = value["part"]["text"].as_str() {
                    text.push_str(chunk);
                }
            }
            "error" if error_message.is_none() => {
                error_message = value["error"]["message"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .map(ToOwned::to_owned)
                    .or_else(|| Some("OpenCode run failed".into()));
            }
            _ => {}
        }
    }
    if !text.trim().is_empty() {
        Ok(text)
    } else if let Some(err) = error_message {
        Err(io::Error::other(err))
    } else if saw_event {
        Ok(String::new())
    } else {
        Ok(raw.to_owned())
    }
}

fn extract_agy_json_output(raw: &str) -> io::Result<String> {
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
        && value.is_object()
    {
        let status = value.get("status").and_then(|v| v.as_str());
        if status == Some("SUCCESS")
            && let Some(text) = value.get("response").and_then(|v| v.as_str())
        {
            return Ok(text.to_owned());
        }
        if status.is_some_and(|s| s != "SUCCESS") {
            let message = value["error"]
                .as_str()
                .or_else(|| value["error"]["message"].as_str())
                .or_else(|| value["message"].as_str())
                .or_else(|| value["response"].as_str())
                .unwrap_or("AGY run failed");
            return Err(io::Error::other(message.to_owned()));
        }
        if let Some(text) = value.get("response").and_then(|v| v.as_str()) {
            return Ok(text.to_owned());
        }
    }
    Ok(raw.to_owned())
}

fn extract_codex_json_output(raw: &str) -> io::Result<String> {
    let mut saw_event = false;
    let mut last_message: Option<String> = None;
    let mut turn_error: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(event_type) = value.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        saw_event = true;
        match event_type {
            "item.completed" if value["item"]["type"] == "agent_message" => {
                if let Some(text) = value["item"]["text"].as_str() {
                    last_message = Some(text.to_owned());
                }
            }
            "turn.failed" => {
                turn_error = value["error"]["message"]
                    .as_str()
                    .map(ToOwned::to_owned)
                    .or_else(|| Some("Codex turn failed".into()));
            }
            "error" if turn_error.is_none() => {
                turn_error = value["message"].as_str().map(ToOwned::to_owned);
            }
            _ => {}
        }
    }
    if let Some(message) = last_message {
        Ok(message)
    } else if let Some(err) = turn_error {
        Err(io::Error::other(err))
    } else if saw_event {
        Ok(String::new())
    } else {
        Ok(raw.to_owned())
    }
}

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

#[derive(Clone, Debug)]
pub struct ProcessRunner {
    timeout: Duration,
    cancel: Option<CancelToken>,
}

impl Default for ProcessRunner {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_CLI_TIMEOUT,
            cancel: None,
        }
    }
}

impl ProcessRunner {
    pub const fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout,
            cancel: None,
        }
    }

    /// Kills the running CLI as soon as `cancel` is set; the run fails with
    /// [`io::ErrorKind::Interrupted`].
    pub fn with_cancel(mut self, cancel: Option<CancelToken>) -> Self {
        self.cancel = cancel;
        self
    }

    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
    }

    /// Runner with the per-CLI timeout budget: OpenCode gets
    /// [`OPENCODE_CLI_TIMEOUT`] for its slow free models, every other CLI
    /// keeps [`DEFAULT_CLI_TIMEOUT`].
    pub const fn for_cli(cli: DesktopCli) -> Self {
        Self {
            timeout: match cli {
                DesktopCli::OpenCode => OPENCODE_CLI_TIMEOUT,
                _ => DEFAULT_CLI_TIMEOUT,
            },
            cancel: None,
        }
    }
}

impl ProcessRunner {
    /// The timeout plus an allowance that grows with the prompt carried in `args`.
    fn budget_for(&self, args: &[String]) -> Duration {
        let bytes: usize = args.iter().map(String::len).sum();
        let extra_kib = bytes
            .saturating_sub(CLI_TIMEOUT_FREE_PROMPT_BYTES)
            .div_ceil(1024);
        let allowance = CLI_TIMEOUT_PER_EXTRA_KIB
            .saturating_mul(u32::try_from(extra_kib).unwrap_or(u32::MAX))
            .min(CLI_TIMEOUT_MAX_ALLOWANCE);
        self.timeout + allowance
    }
}

impl CommandRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[String]) -> io::Result<String> {
        if self.cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "AI CLI cancelled",
            ));
        }
        let is_agy = is_program_name(program, "agy");
        let is_codex = is_program_name(program, "codex");
        let is_claude = is_program_name(program, "claude");
        let is_opencode = is_program_name(program, "opencode");
        let is_grok = is_program_name(program, "grok");
        let search_path = cli_search_path();
        let resolved = search_path
            .as_deref()
            .and_then(|path| resolve_program(program, path));
        let mut command = match &resolved {
            Some(path) => Command::new(path),
            None => Command::new(program),
        };
        if let Some(path) = &search_path {
            command.env("PATH", path);
        }
        if is_opencode {
            command.env("OPENCODE_PERMISSION", r#""deny""#);
            command.env("OPENCODE_DISABLE_CLAUDE_CODE", "1");
            if let Some((home, config_home, config, data_home)) = prepare_isolated_opencode_home() {
                command.env("HOME", home);
                command.env("XDG_CONFIG_HOME", config_home);
                command.env("XDG_DATA_HOME", data_home);
                command.env("OPENCODE_CONFIG_DIR", config);
            }
            command.current_dir(std::env::temp_dir());
        }
        if is_codex {
            command.current_dir(std::env::temp_dir());
            if let Some(isolated_home) = prepare_isolated_codex_home() {
                command.env("CODEX_HOME", isolated_home);
            }
        }
        if is_agy && let Some(isolated_home) = prepare_isolated_agy_home() {
            command.env("HOME", isolated_home);
        }
        if is_grok {
            command.envs(GROK_LOCKDOWN_ENV.iter().copied());
            if let Some(isolated_home) = prepare_isolated_grok_home() {
                command.env("GROK_HOME", isolated_home);
            }
        }
        if is_claude || is_grok || is_agy {
            command.current_dir(std::env::temp_dir());
        }
        let streaming_cli: Option<&'static str> =
            if is_codex && args.iter().any(|arg| arg == "--json") {
                Some("codex")
            } else if is_claude
                && args
                    .windows(2)
                    .any(|pair| pair[0] == "--output-format" && pair[1] == "stream-json")
            {
                Some("claude")
            } else if is_opencode
                && args
                    .windows(2)
                    .any(|pair| pair[0] == "--format" && pair[1] == "json")
            {
                Some("opencode")
            } else {
                None
            };
        let mut child = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let stderr_handle = child.stderr.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + self.budget_for(args);
        if let Some(cli_name) = streaming_cli {
            let (tx, rx) = mpsc::channel();
            let stdout_handle = child.stdout.take().map(|pipe| {
                thread::spawn(move || {
                    let mut reader = BufReader::new(pipe);
                    let mut all_bytes = Vec::new();
                    let mut line = Vec::new();
                    let mut saw_text = false;
                    loop {
                        line.clear();
                        match reader.read_until(b'\n', &mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                all_bytes.extend_from_slice(&line);
                                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&line)
                                    && is_early_completion_event(cli_name, &val, &mut saw_text)
                                {
                                    let _ = tx.send(StdoutDone::Early(all_bytes));
                                    return;
                                }
                            }
                        }
                    }
                    let _ = tx.send(StdoutDone::Eof(all_bytes));
                })
            });

            let mut eof_stdout = None;
            let status = loop {
                match rx.try_recv() {
                    Ok(StdoutDone::Early(bytes)) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        if let Some(handle) = stdout_handle {
                            let _ = handle.join();
                        }
                        // Detached: killed CLI descendants may inherit and hold stderr open.
                        drop(stderr_handle);
                        return String::from_utf8(bytes).map_err(io::Error::other);
                    }
                    Ok(StdoutDone::Eof(bytes)) => {
                        eof_stdout = Some(bytes);
                    }
                    Err(_) => {}
                }
                match child.try_wait()? {
                    Some(status) => break status,
                    None if self.cancelled() => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "AI CLI cancelled",
                        ));
                    }
                    None if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "AI CLI timed out"));
                    }
                    None => thread::sleep(CLI_POLL_INTERVAL),
                }
            };

            let stdout = eof_stdout
                .or_else(|| {
                    rx.recv().ok().map(|done| match done {
                        StdoutDone::Early(bytes) | StdoutDone::Eof(bytes) => bytes,
                    })
                })
                .unwrap_or_default();
            if let Some(handle) = stdout_handle {
                let _ = handle.join();
            }
            let stderr = stderr_handle
                .and_then(|handle| handle.join().ok())
                .unwrap_or_default();
            if !status.success() {
                if stderr.iter().all(u8::is_ascii_whitespace)
                    && let Ok(raw_stdout) = std::str::from_utf8(&stdout)
                {
                    let extracted = match cli_name {
                        "codex" => extract_codex_json_output(raw_stdout),
                        "claude" => extract_claude_json_output(raw_stdout),
                        "opencode" => extract_opencode_json_output(raw_stdout),
                        _ => Ok(String::new()),
                    };
                    if let Err(err) = extracted {
                        return Err(format_cli_failure(status, err.to_string().as_bytes()));
                    }
                }
                return Err(format_cli_failure(status, &stderr));
            }
            return String::from_utf8(stdout).map_err(io::Error::other);
        }

        let stdout_handle = child.stdout.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });

        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None if self.cancelled() => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "AI CLI cancelled",
                    ));
                }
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
            if is_agy
                && stderr.iter().all(u8::is_ascii_whitespace)
                && let Ok(raw_stdout) = std::str::from_utf8(&stdout)
                && let Err(err) = extract_agy_json_output(raw_stdout)
            {
                return Err(format_cli_failure(status, err.to_string().as_bytes()));
            }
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

fn extra_args_set_effort(extra_args: &[String]) -> bool {
    extra_args
        .iter()
        .any(|arg| arg == "--effort" || arg.starts_with("--effort="))
}

/// Claude CLI effort for background proactive analysis in fast mode. Measured on a 250-block
/// note with Haiku: default effort spent 5.7k of 7.4k output tokens thinking (~30 s, past the
/// CLI timeout); `low` took ~19 s with the same answers. Explicit requests keep the default.
const CLAUDE_FAST_ANALYSIS_EFFORT: &str = "low";

fn extra_args_set_settings(extra_args: &[String]) -> bool {
    extra_args
        .iter()
        .any(|arg| arg == "--settings" || arg.starts_with("--settings="))
}

fn is_fast_mode_cli_rejection(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    ) {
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
        "--effort",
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
            // `--no-server` keeps AGY from attaching to a shared server that was
            // started with the user's real `~/.gemini` (MCP servers, hooks).
            DesktopCli::Agy => (
                "agy",
                &[
                    "--disable-slash-commands",
                    "--no-server",
                    "--output-format",
                    "json",
                ],
            ),
            DesktopCli::Claude => (
                "claude",
                &[
                    "-p",
                    "--tools",
                    "",
                    "--no-session-persistence",
                    "--disable-slash-commands",
                    "--strict-mcp-config",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                ],
            ),
            DesktopCli::Codex => (
                "codex",
                &[
                    "exec",
                    "--ephemeral",
                    "--no-subagents",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "--json",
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
            DesktopCli::OpenCode => ("opencode", &["run", "--archived", "--format", "json"]),
        };
        let support = cli_fast_mode_support(self.cli, self.model.as_deref());
        let codex_overridden = extra_args_set_codex_service_tier(&self.extra_args);
        let settings_overridden = extra_args_set_settings(&self.extra_args);
        let reduce_effort = self.cli == DesktopCli::Claude
            && request.task == TaskCategory::Suggestion
            && !extra_args_set_effort(&self.extra_args);
        let system_prompt = request.system_with_hint();
        let prompt = format!("{system_prompt}\n\n{}", request.user_prompt);
        let build_args = |fast_override: Option<bool>| {
            let mut args: Vec<String> = flags.iter().map(|arg| (*arg).into()).collect();
            if self.cli == DesktopCli::Claude {
                args.extend(["--system-prompt".into(), system_prompt.clone()]);
            }
            // A user-supplied `--settings` in extra args is trusted and replaces
            // the lockdown, mirroring how Claude's fast-mode settings yield.
            if self.cli == DesktopCli::Agy && !settings_overridden {
                args.extend(["--settings".into(), AGY_LOCKDOWN_SETTINGS.into()]);
            }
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
                    (DesktopCli::Claude, FastModeSupport::Supported(_)) if !settings_overridden => {
                        if fast_enabled {
                            args.extend(["--settings".into(), r#"{"fastMode":true}"#.into()]);
                        } else {
                            args.extend(["--settings".into(), r#"{"fastMode":false}"#.into()]);
                        }
                    }
                    _ => {}
                }
                if fast_enabled && reduce_effort {
                    args.extend(["--effort".into(), CLAUDE_FAST_ANALYSIS_EFFORT.into()]);
                }
            }
            if let Some(model) = &self.model {
                args.extend(["--model".into(), model.clone()]);
            }
            args.extend(self.extra_args.iter().cloned());
            if self.cli == DesktopCli::Grok {
                args.push(format!("--single={prompt}"));
            } else if self.cli == DesktopCli::Agy {
                args.extend(["-p".into(), prompt.clone()]);
            } else if self.cli == DesktopCli::Claude {
                args.extend(["--".into(), request.user_prompt.clone()]);
            } else {
                args.extend(["--".into(), prompt.clone()]);
            }
            args
        };
        let injected_fast = self.fast_mode
            && (reduce_effort
                || matches!(support, FastModeSupport::Supported(_))
                    && match self.cli {
                        DesktopCli::Codex => !codex_overridden,
                        DesktopCli::Claude => !settings_overridden,
                        DesktopCli::Agy | DesktopCli::Grok | DesktopCli::OpenCode => false,
                    });
        let invoke = |args: &[String]| -> io::Result<String> {
            let output = self.runner.run(program, args)?;
            match self.cli {
                DesktopCli::Agy => extract_agy_json_output(&output),
                DesktopCli::Codex => extract_codex_json_output(&output),
                DesktopCli::Claude => extract_claude_json_output(&output),
                DesktopCli::OpenCode => extract_opencode_json_output(&output),
                DesktopCli::Grok => Ok(output),
            }
        };
        let result = match invoke(&build_args(Some(self.fast_mode))) {
            Err(error) if injected_fast && is_fast_mode_cli_rejection(&error) => {
                invoke(&build_args(None))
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        DEFAULT_CLI_TIMEOUT, OPENCODE_CLI_TIMEOUT, ProcessRunner, extract_codex_json_output,
        has_custom_codex_config,
    };
    use crate::DesktopCli;

    #[test]
    fn timeout_grows_with_the_prompt_up_to_a_cap() {
        let runner = ProcessRunner::default();
        let prompt = |kib: usize| vec!["x".repeat(kib * 1024)];
        assert_eq!(runner.budget_for(&prompt(4)), DEFAULT_CLI_TIMEOUT);
        assert_eq!(runner.budget_for(&prompt(16)), DEFAULT_CLI_TIMEOUT);
        // The measured 250-block note: ~31 KiB of prompt.
        assert_eq!(
            runner.budget_for(&prompt(31)),
            DEFAULT_CLI_TIMEOUT + Duration::from_secs(15)
        );
        assert_eq!(
            runner.budget_for(&prompt(4096)),
            DEFAULT_CLI_TIMEOUT + super::CLI_TIMEOUT_MAX_ALLOWANCE
        );
    }

    #[test]
    fn opencode_runner_timeout_covers_free_model_latency() {
        // OpenCode free models routinely exceed the 30s default on a realistic
        // compiler prompt (measured 21-100s to step_finish); the runner for
        // that CLI must allow materially longer while other CLIs keep 30s.
        assert_eq!(
            ProcessRunner::for_cli(DesktopCli::OpenCode).timeout,
            OPENCODE_CLI_TIMEOUT
        );
        assert_eq!(OPENCODE_CLI_TIMEOUT, Duration::from_secs(300));
        for cli in [
            DesktopCli::Agy,
            DesktopCli::Claude,
            DesktopCli::Codex,
            DesktopCli::Grok,
        ] {
            assert_eq!(
                ProcessRunner::for_cli(cli).timeout,
                DEFAULT_CLI_TIMEOUT,
                "{cli:?} must keep the default timeout"
            );
        }
    }

    #[test]
    fn codex_json_output_surfaces_turn_failed_error() {
        let raw = r#"{"type":"thread.started","thread_id":"t1"}
{"type":"turn.failed","error":{"message":"You’ve hit your usage limit."}}"#;
        let err = extract_codex_json_output(raw).unwrap_err();
        assert!(err.to_string().contains("usage limit"));
    }

    #[test]
    fn custom_codex_config_detection_preserves_non_default_providers_and_keyring() {
        let standard = r#"
            service_tier = "default"
            model_provider = "openai"
            model_instructions_file = "/tmp/instructions.md"

            [plugins."github@openai-curated"]
            enabled = true
        "#;
        assert!(!has_custom_codex_config(standard));

        assert!(has_custom_codex_config(
            r#"[model_providers.custom]
               base_url = "https://example.invalid/v1""#
        ));
        assert!(has_custom_codex_config(r#"model_provider = "azure""#));
        assert!(has_custom_codex_config(
            r#"chatgpt_base_url = "https://proxy.invalid""#
        ));
        assert!(has_custom_codex_config(
            r#"openai_base_url = "https://proxy.invalid/v1""#
        ));
        assert!(has_custom_codex_config(
            r#"cli_auth_credentials_store = "keyring""#
        ));
    }
}
