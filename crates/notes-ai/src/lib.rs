use std::fmt;

pub use notes_domain::{
    AiRoutingConfig, CloudProviderKind, DesktopCli, ProviderConfig, TaskCategory,
};

#[cfg(not(target_arch = "wasm32"))]
mod cli;
mod compiler;
mod fast_mode;
mod http;
mod mock;

#[cfg(not(target_arch = "wasm32"))]
pub use cli::{CommandRunner, DesktopCliProvider, ProcessRunner, set_cli_search_path};
pub use compiler::{CompileOutcome, ViewSpecCompiler};
pub use fast_mode::{
    FastModeMechanism, FastModeSupport, cli_fast_mode_support, cloud_fast_mode_support,
    fast_mode_support, ollama_fast_mode_support,
};
pub use http::{CloudByokProvider, CurlTransport, HttpError, HttpTransport, OllamaProvider};
pub use mock::MockAiProvider;

#[derive(Clone)]
pub struct AiRequest {
    pub task: TaskCategory,
    pub system_prompt: String,
    pub user_prompt: String,
    pub json_schema_hint: Option<String>,
}

impl AiRequest {
    fn system_with_hint(&self) -> String {
        match &self.json_schema_hint {
            Some(hint) => format!("{}\n\nJSON output contract:\n{hint}", self.system_prompt),
            None => self.system_prompt.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AiResponse {
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiError {
    ProviderDisabled,
    MissingApiKey,
    InvalidEndpoint,
    UnsupportedPlatform,
    TransportFailed,
    CliNotFound(DesktopCli),
    CliFailed(String),
    InvalidResponse,
    InvalidSelection,
    InvalidViewSpec,
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CliNotFound(cli) => write!(f, "Desktop CLI not found: {cli:?}"),
            Self::CliFailed(msg) => write!(f, "AI CLI failed: {msg}"),
            error => f.write_str(match error {
                Self::ProviderDisabled => "AI provider is disabled",
                Self::MissingApiKey => "Cloud AI API key is not configured",
                Self::InvalidEndpoint => "Invalid AI endpoint",
                Self::UnsupportedPlatform => "AI transport is unavailable on this platform",
                Self::TransportFailed => "AI HTTP request failed",
                Self::InvalidResponse => "Invalid AI response",
                Self::InvalidSelection => "Selection is not a valid UTF-8 byte range",
                Self::InvalidViewSpec => "Invalid View Spec",
                Self::CliNotFound(_) | Self::CliFailed(_) => unreachable!(),
            }),
        }
    }
}

impl std::error::Error for AiError {}

pub trait AiProvider {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError>;
}

impl<P: AiProvider + ?Sized> AiProvider for &P {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        (**self).complete(request)
    }
}

/// A fixed response fixture for exercising a particular compiler response.
pub struct MockProvider(pub String);

impl AiProvider for MockProvider {
    fn complete(&self, _: &AiRequest) -> Result<AiResponse, AiError> {
        Ok(AiResponse {
            text: self.0.clone(),
        })
    }
}

/// Cooperative cancellation for an AI request: a desktop CLI run polls it and kills the
/// child process once it is set, instead of running to completion for a discarded result.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A guard that cancels the token when dropped. Keep it in the async task that owns the
    /// request: dropping the task (how callers cancel work) then stops the request too.
    pub fn cancel_on_drop(&self) -> CancelOnDrop {
        CancelOnDrop(self.clone())
    }
}

/// Cancels its token when dropped; see [`CancelToken::cancel_on_drop`].
#[derive(Debug)]
pub struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub struct AiRouter<T = CurlTransport> {
    config: AiRoutingConfig,
    transport: T,
    cancel: Option<CancelToken>,
}

impl Default for AiRouter {
    fn default() -> Self {
        Self::new(AiRoutingConfig::default(), CurlTransport)
    }
}

impl<T: HttpTransport> AiRouter<T> {
    pub fn new(config: AiRoutingConfig, transport: T) -> Self {
        Self {
            config,
            transport,
            cancel: None,
        }
    }

    /// Desktop CLI runs started by this router stop (and kill their process) once `cancel`
    /// is set.
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn route(&self, category: TaskCategory) -> Option<&ProviderConfig> {
        self.config.route(category)
    }
}

impl<T: HttpTransport> AiProvider for AiRouter<T> {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        match self.route(request.task) {
            Some(ProviderConfig::CloudByok {
                kind,
                endpoint,
                model,
                api_key_env,
                inline_api_key,
            }) => {
                let response = CloudByokProvider::new(
                    *kind,
                    endpoint,
                    model,
                    api_key_env,
                    inline_api_key.clone(),
                    &self.transport,
                )
                .with_fast_mode(self.config.fast_mode)
                .complete(request);
                if response == Err(AiError::MissingApiKey) {
                    MockAiProvider.complete(request)
                } else {
                    response
                }
            }
            Some(ProviderConfig::Ollama {
                endpoint,
                model,
                enabled,
            }) => OllamaProvider::new(endpoint, model, *enabled, &self.transport)
                .with_fast_mode(self.config.fast_mode)
                .complete(request),
            #[cfg(not(target_arch = "wasm32"))]
            Some(ProviderConfig::DesktopCli {
                cli,
                model,
                extra_args,
            }) => DesktopCliProvider::new(
                *cli,
                model.clone(),
                extra_args.clone(),
                ProcessRunner::for_cli(*cli).with_cancel(self.cancel.clone()),
            )
            .with_fast_mode(self.config.fast_mode)
            .complete(request),
            #[cfg(target_arch = "wasm32")]
            Some(ProviderConfig::DesktopCli { .. }) => Err(AiError::UnsupportedPlatform),
            None => MockAiProvider.complete(request),
        }
    }
}
