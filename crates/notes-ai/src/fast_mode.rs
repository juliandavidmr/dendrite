use notes_domain::{CloudProviderKind, DesktopCli, ProviderConfig};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FastModeMechanism {
    OpenAiPriorityTier,
    AnthropicFastSpeed,
    GeminiPriorityTier,
    XaiPriorityTier,
    OllamaDisableThinking,
    OllamaLowThinking,
    CodexFastTier,
    ClaudeCliFastMode,
}

impl FastModeMechanism {
    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenAiPriorityTier => "OpenAI priority tier",
            Self::AnthropicFastSpeed => "Anthropic fast mode",
            Self::GeminiPriorityTier => "Gemini priority tier",
            Self::XaiPriorityTier => "xAI priority tier",
            Self::OllamaDisableThinking => "Ollama thinking disabled",
            Self::OllamaLowThinking => "Ollama low thinking",
            Self::CodexFastTier => "Codex fast tier",
            Self::ClaudeCliFastMode => "Claude fast mode",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FastModeSupport {
    Supported(FastModeMechanism),
    Unsupported(&'static str),
}

fn matches_family(model: &str, prefix: &str) -> bool {
    model
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-') || rest.starts_with('.'))
}

fn endpoint_host(endpoint: &str) -> Option<&str> {
    let without_scheme = endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"))?;
    let authority = without_scheme.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

fn extract_gemini_endpoint_model(endpoint: &str) -> Option<&str> {
    let without_suffix = endpoint.strip_suffix(":generateContent")?;
    let (_, model) = without_suffix.rsplit_once("models/")?;
    (!model.is_empty()).then_some(model)
}

fn supports_openai_fast_mode(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() || m.starts_with("ft:") || m.contains(":ft-") {
        return false;
    }
    const DISALLOWED: &[&str] = &[
        "embedding",
        "whisper",
        "tts",
        "dall-e",
        "image",
        "moderation",
        "audio",
        "realtime",
        "transcribe",
        "search",
        "deep-research",
    ];
    if DISALLOWED.iter().any(|token| m.contains(token)) {
        return false;
    }
    matches_family(&m, "gpt-6")
        || (matches_family(&m, "gpt-5") && !m.contains("-nano") && !m.contains("-pro"))
        || (matches_family(&m, "gpt-4.1") && !m.contains("-nano"))
        || matches_family(&m, "gpt-4o")
        || (matches_family(&m, "o3") && !m.contains("-pro"))
        || matches_family(&m, "o4-mini")
}

fn supports_anthropic_fast_mode(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    matches_family(&m, "claude-opus-5")
        || matches_family(&m, "claude-opus-6")
        || matches_family(&m, "claude-fable-5-2")
        || matches_family(&m, "claude-fable-5.2")
        || matches_family(&m, "claude-mythos-5-2")
        || matches_family(&m, "claude-mythos-5.2")
}

fn supports_gemini_fast_mode(endpoint: &str, model: &str) -> bool {
    let raw = if model.trim().is_empty() {
        extract_gemini_endpoint_model(endpoint).unwrap_or("")
    } else {
        model
    };
    let m = raw
        .trim()
        .trim_start_matches("models/")
        .to_ascii_lowercase();
    const SUPPORTED: &[&str] = &[
        "gemini-4-carbon",
        "gemini-4-neon",
        "gemini-4-hydrogen",
        "gemini-3.8-flash",
        "gemini-3.6-flash",
        "gemini-3.5-flash-lite",
        "gemini-3.1-flash-lite",
        "gemini-3.1-pro-preview",
        "gemini-3-flash-preview",
        "gemini-2.5-flash-lite",
    ];
    SUPPORTED.iter().any(|prefix| {
        m.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

fn supports_xai_fast_mode(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        return false;
    }
    const DISALLOWED: &[&str] = &[
        "image",
        "video",
        "imagine",
        "embedding",
        "audio",
        "tts",
        "realtime",
    ];
    if DISALLOWED.iter().any(|token| m.contains(token)) {
        return false;
    }
    matches_family(&m, "grok-4") || matches_family(&m, "grok-3")
}

pub fn cloud_fast_mode_support(
    kind: CloudProviderKind,
    endpoint: &str,
    model: &str,
) -> FastModeSupport {
    match kind {
        CloudProviderKind::OpenAi => {
            if supports_openai_fast_mode(model) {
                FastModeSupport::Supported(FastModeMechanism::OpenAiPriorityTier)
            } else {
                FastModeSupport::Unsupported("This model does not support OpenAI priority tier")
            }
        }
        CloudProviderKind::Anthropic => {
            if supports_anthropic_fast_mode(model) {
                FastModeSupport::Supported(FastModeMechanism::AnthropicFastSpeed)
            } else {
                FastModeSupport::Unsupported("This model does not support Anthropic fast mode")
            }
        }
        CloudProviderKind::Gemini => {
            if supports_gemini_fast_mode(endpoint, model) {
                FastModeSupport::Supported(FastModeMechanism::GeminiPriorityTier)
            } else {
                FastModeSupport::Unsupported("This model does not support Gemini priority tier")
            }
        }
        CloudProviderKind::OpenAiCompatible => match endpoint_host(endpoint) {
            Some(host) if host.eq_ignore_ascii_case("api.openai.com") => {
                if supports_openai_fast_mode(model) {
                    FastModeSupport::Supported(FastModeMechanism::OpenAiPriorityTier)
                } else {
                    FastModeSupport::Unsupported("This model does not support OpenAI priority tier")
                }
            }
            Some(host) if host.eq_ignore_ascii_case("api.x.ai") => {
                if supports_xai_fast_mode(model) {
                    FastModeSupport::Supported(FastModeMechanism::XaiPriorityTier)
                } else {
                    FastModeSupport::Unsupported("This model does not support xAI priority tier")
                }
            }
            _ => FastModeSupport::Unsupported(
                "Fast mode is only applied to known compatible endpoints",
            ),
        },
    }
}

pub fn ollama_fast_mode_support(model: &str) -> FastModeSupport {
    let m = model.trim().to_ascii_lowercase();
    let without_registry = m.rsplit('/').next().unwrap_or(&m);
    let base = without_registry
        .split(':')
        .next()
        .unwrap_or(without_registry);
    if matches_family(base, "gpt-oss") {
        FastModeSupport::Supported(FastModeMechanism::OllamaLowThinking)
    } else if matches_family(base, "qwen3")
        || matches_family(base, "deepseek-r1")
        || matches_family(base, "deepseek-v3.1")
        || matches_family(base, "deepseek-v3.2")
        || matches_family(base, "qwq")
        || matches_family(base, "cogito")
        || matches_family(base, "magistral")
    {
        FastModeSupport::Supported(FastModeMechanism::OllamaDisableThinking)
    } else {
        FastModeSupport::Unsupported("This Ollama model does not expose a thinking toggle")
    }
}

pub fn cli_fast_mode_support(cli: DesktopCli, model: Option<&str>) -> FastModeSupport {
    let selected = model
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("default"));
    match cli {
        DesktopCli::Codex => match selected {
            None => FastModeSupport::Supported(FastModeMechanism::CodexFastTier),
            Some(m) => {
                let lower = m.to_ascii_lowercase();
                if supports_openai_fast_mode(m)
                    || matches_family(&lower, "gpt-reserve")
                    || matches_family(&lower, "codex-auto-review")
                {
                    FastModeSupport::Supported(FastModeMechanism::CodexFastTier)
                } else {
                    FastModeSupport::Unsupported("This model does not support Codex fast mode")
                }
            }
        },
        DesktopCli::Claude => match selected {
            None => FastModeSupport::Supported(FastModeMechanism::ClaudeCliFastMode),
            Some(m) if m.eq_ignore_ascii_case("opus") || supports_anthropic_fast_mode(m) => {
                FastModeSupport::Supported(FastModeMechanism::ClaudeCliFastMode)
            }
            Some(_) => FastModeSupport::Unsupported("This model does not support Claude fast mode"),
        },
        DesktopCli::Agy => FastModeSupport::Unsupported(
            "AGY CLI speed is controlled by the selected model variant and reasoning effort",
        ),
        DesktopCli::Grok => FastModeSupport::Unsupported(
            "Grok CLI manages fast mode via your plan or ~/.grok/config.toml",
        ),
        DesktopCli::OpenCode => FastModeSupport::Unsupported(
            "OpenCode CLI manages model speed via model variants or opencode.jsonc",
        ),
    }
}

pub fn fast_mode_support(provider: &ProviderConfig) -> FastModeSupport {
    match provider {
        ProviderConfig::CloudByok {
            kind,
            endpoint,
            model,
            ..
        } => cloud_fast_mode_support(*kind, endpoint, model),
        ProviderConfig::Ollama { model, .. } => ollama_fast_mode_support(model),
        ProviderConfig::DesktopCli { cli, model, .. } => {
            cli_fast_mode_support(*cli, model.as_deref())
        }
    }
}
