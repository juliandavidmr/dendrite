//! Manual execution of code extracted from notes. Bash is not a sandbox.

use std::{fmt, ops::Range};

#[cfg(all(not(target_arch = "wasm32"), unix))]
mod bash;
mod js;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodeLanguage {
    JavaScript,
    Bash,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodeBlock {
    /// Unique within a markdown snapshot; not a persistent ID.
    pub id: usize,
    pub language: CodeLanguage,
    /// UTF-8 byte range including the opening and closing fence lines.
    pub source_bytes: Range<usize>,
    /// Zero-based opening fence line.
    pub line: usize,
    pub code: String,
}

/// Extract complete top-level backtick or tilde fences without executing them.
pub fn extract_code_blocks(markdown: &str) -> Vec<CodeBlock> {
    let mut blocks = Vec::new();
    let mut open = None;
    let mut offset = 0;
    for (line, raw) in markdown.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += raw.len();
        let text = raw.trim_end_matches(['\n', '\r']);
        let trimmed = text.trim_start_matches(' ');
        if text.len() - trimmed.len() > 3 {
            continue;
        }
        let Some(marker @ (b'`' | b'~')) = trimmed.bytes().next() else {
            continue;
        };
        let width = trimmed.bytes().take_while(|&b| b == marker).count();
        if width < 3 {
            continue;
        }
        let info = &trimmed[width..];
        if let Some((opener, min_width, language, begin, code_begin, first_line)) = open {
            if marker == opener && width >= min_width && info.trim().is_empty() {
                if let Some(language) = language {
                    blocks.push(CodeBlock {
                        id: begin,
                        language,
                        source_bytes: begin..offset,
                        line: first_line,
                        code: markdown[code_begin..start].to_owned(),
                    });
                }
                open = None;
            }
        } else if marker != b'`' || !info.contains('`') {
            let language = match info.split_whitespace().next() {
                Some("js" | "javascript") => Some(CodeLanguage::JavaScript),
                Some("bash" | "sh") => Some(CodeLanguage::Bash),
                _ => None,
            };
            open = Some((marker, width, language, start, offset, line));
        }
    }
    blocks
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionTrigger {
    ManualUserClick,
    ReactiveUpdate,
    AiTriggered,
    AutoLoad,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunnerPolicy {
    pub allow_js: bool,
    pub allow_bash_desktop: bool,
    pub max_steps: usize,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
}

impl Default for RunnerPolicy {
    fn default() -> Self {
        Self {
            allow_js: true,
            allow_bash_desktop: false,
            max_steps: 10_000,
            timeout_ms: 1_000,
            max_output_bytes: 16 * 1024,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExecutionOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    /// Wall-clock duration for Bash; zero for deterministic JavaScript.
    pub duration_ms: u64,
    pub truncated: bool,
    pub timed_out: bool,
    /// Last JavaScript expression value, or None for undefined or Bash.
    pub value: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutionError {
    ManualTriggerRequired,
    JavaScriptDisabled,
    BashOptInRequired,
    UnsupportedOnWeb,
    BashUnavailable,
    StepLimitExceeded,
    JavaScript(String),
    BashIo(String),
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManualTriggerRequired => {
                f.write_str("Code execution requires a manual user click")
            }
            Self::JavaScriptDisabled => f.write_str("JavaScript execution is disabled"),
            Self::BashOptInRequired => {
                f.write_str("Bash execution is turned off. Enable it in Settings → Code execution → Allow Desktop Bash Execution")
            }
            Self::UnsupportedOnWeb => f.write_str("Bash is unavailable on the web"),
            Self::BashUnavailable => f.write_str("Desktop Bash requires Unix and /bin/bash"),
            Self::StepLimitExceeded => {
                f.write_str("JavaScript execution exhausted its step budget")
            }
            Self::JavaScript(reason) => write!(f, "JavaScript: {reason}"),
            Self::BashIo(reason) => write!(f, "Bash: {reason}"),
        }
    }
}

impl std::error::Error for ExecutionError {}

pub struct CodeRunner;

impl CodeRunner {
    /// Callers must supply ManualUserClick only from an explicit user action.
    pub fn execute(
        block: &CodeBlock,
        trigger: ExecutionTrigger,
        policy: &RunnerPolicy,
    ) -> Result<ExecutionOutput, ExecutionError> {
        if trigger != ExecutionTrigger::ManualUserClick {
            return Err(ExecutionError::ManualTriggerRequired);
        }

        match block.language {
            CodeLanguage::JavaScript if !policy.allow_js => Err(ExecutionError::JavaScriptDisabled),
            CodeLanguage::JavaScript => js::run(&block.code, policy),
            #[cfg(target_arch = "wasm32")]
            CodeLanguage::Bash => Err(ExecutionError::UnsupportedOnWeb),
            #[cfg(not(target_arch = "wasm32"))]
            CodeLanguage::Bash if !policy.allow_bash_desktop => {
                Err(ExecutionError::BashOptInRequired)
            }
            #[cfg(all(not(target_arch = "wasm32"), unix))]
            CodeLanguage::Bash => bash::run(&block.code, policy)
                .map_err(|error| ExecutionError::BashIo(error.to_string())),
            #[cfg(all(not(target_arch = "wasm32"), not(unix)))]
            CodeLanguage::Bash => Err(ExecutionError::BashUnavailable),
        }
    }
}

#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Capture {
    fn push(&mut self, bytes: &[u8], remaining: &mut usize) {
        let len = bytes.len().min(*remaining);
        self.bytes.extend_from_slice(&bytes[..len]);
        *remaining -= len;
        self.truncated |= len < bytes.len();
    }

    fn into_text(self) -> String {
        // Replace invalid bytes without expanding past the original byte count.
        let mut text = String::new();
        let mut bytes = self.bytes.as_slice();
        while let Err(error) = std::str::from_utf8(bytes) {
            let (valid, rest) = bytes.split_at(error.valid_up_to());
            text.push_str(std::str::from_utf8(valid).expect("valid UTF-8 prefix"));
            match error.error_len() {
                Some(len) => {
                    text.push('?');
                    bytes = &rest[len..];
                }
                None => return text,
            }
        }
        text.push_str(std::str::from_utf8(bytes).expect("valid UTF-8 remainder"));
        text
    }
}
