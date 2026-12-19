use serde_json::{Value, json};

use crate::{
    AiError, AiProvider, AiRequest, AiResponse, CloudProviderKind, FastModeMechanism,
    FastModeSupport, cloud_fast_mode_support, ollama_fast_mode_support,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HttpError {
    Status(u16),
    Other(AiError),
}

impl From<HttpError> for AiError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Status(_) => AiError::TransportFailed,
            HttpError::Other(err) => err,
        }
    }
}

pub trait HttpTransport {
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError>;

    fn post_with_status(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, HttpError> {
        self.post(endpoint, headers, body).map_err(HttpError::Other)
    }
}

impl<T: HttpTransport + ?Sized> HttpTransport for &T {
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError> {
        (**self).post(endpoint, headers, body)
    }

    fn post_with_status(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, HttpError> {
        (**self).post_with_status(endpoint, headers, body)
    }
}

/// Native default; requires curl on PATH. On WASM, inject a platform transport.
pub struct CurlTransport;

impl HttpTransport for CurlTransport {
    #[cfg(not(target_arch = "wasm32"))]
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError> {
        self.post_with_status(endpoint, headers, body)
            .map_err(Into::into)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn post_with_status(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, HttpError> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
            return Err(HttpError::Other(AiError::InvalidEndpoint));
        }

        // Send credentials and note text over stdin, not in process arguments or diagnostics.
        fn option(name: &str, value: &str) -> Result<String, HttpError> {
            if value.chars().any(char::is_control) {
                return Err(HttpError::Other(AiError::TransportFailed));
            }
            let value = value.replace('\\', "\\\\").replace('"', "\\\"");
            Ok(format!("{name} = \"{value}\"\n"))
        }

        let mut config = option("url", endpoint)?;
        config.push_str(&option("data-raw", &body.to_string())?);
        for (name, value) in headers {
            config.push_str(&option("header", &format!("{name}: {value}"))?);
        }

        let mut child = Command::new("curl")
            .args([
                "--disable",
                "--silent",
                "--write-out",
                "\n%{http_code}",
                "--globoff",
                "--proto",
                "=http,https",
                "--max-time",
                "60",
                "--max-filesize",
                "2097152",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| HttpError::Other(AiError::TransportFailed))?;
        let write = child
            .stdin
            .take()
            .ok_or(HttpError::Other(AiError::TransportFailed))?
            .write_all(config.as_bytes());
        let output = child
            .wait_with_output()
            .map_err(|_| HttpError::Other(AiError::TransportFailed))?;
        write.map_err(|_| HttpError::Other(AiError::TransportFailed))?;
        if !output.status.success() {
            return Err(HttpError::Other(AiError::TransportFailed));
        }
        let (body_bytes, code_bytes) = match output.stdout.iter().rposition(|&b| b == b'\n') {
            Some(idx) => (&output.stdout[..idx], &output.stdout[idx + 1..]),
            None => (&[][..], output.stdout.as_slice()),
        };
        let status: u16 = std::str::from_utf8(code_bytes)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .filter(|&code| code >= 100)
            .ok_or(HttpError::Other(AiError::TransportFailed))?;
        if !(200..300).contains(&status) {
            return Err(HttpError::Status(status));
        }
        serde_json::from_slice(body_bytes).map_err(|_| HttpError::Other(AiError::InvalidResponse))
    }

    #[cfg(target_arch = "wasm32")]
    fn post(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<Value, AiError> {
        Err(AiError::UnsupportedPlatform)
    }
}

pub struct CloudByokProvider<'a, T = CurlTransport> {
    kind: CloudProviderKind,
    endpoint: &'a str,
    model: &'a str,
    api_key_env: &'a str,
    inline_api_key: Option<String>,
    fast_mode: bool,
    transport: T,
}

impl<'a, T> CloudByokProvider<'a, T> {
    /// Accepts either an API base URL (e.g. `https://api.openai.com/v1`) or the full operation URL.
    pub fn new(
        kind: CloudProviderKind,
        endpoint: &'a str,
        model: &'a str,
        api_key_env: &'a str,
        inline_api_key: Option<String>,
        transport: T,
    ) -> Self {
        Self {
            kind,
            endpoint,
            model,
            api_key_env,
            inline_api_key,
            fast_mode: true,
            transport,
        }
    }

    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }
}

impl<T: HttpTransport> AiProvider for CloudByokProvider<'_, T> {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        use CloudProviderKind::*;
        let key = self
            .inline_api_key
            .clone()
            .filter(|key| !key.trim().is_empty())
            .or_else(|| {
                std::env::var(self.api_key_env)
                    .ok()
                    .filter(|key| !key.trim().is_empty())
            })
            .ok_or(AiError::MissingApiKey)?;
        if !self.endpoint.starts_with("https://") || key.chars().any(char::is_control) {
            return Err(AiError::InvalidEndpoint);
        }
        let system = request.system_with_hint();
        let mut base_headers = vec![("Content-Type", "application/json")];
        let bearer;
        let (endpoint, base_body) = match self.kind {
            OpenAi | OpenAiCompatible => {
                bearer = format!("Bearer {key}");
                base_headers.push(("Authorization", &bearer));
                (
                    operation_url(self.endpoint, "chat/completions"),
                    json!({
                        "model": self.model, "messages": messages(system, &request.user_prompt)
                    }),
                )
            }
            Anthropic => {
                base_headers.extend([
                    ("x-api-key", key.as_str()),
                    ("anthropic-version", "2023-06-01"),
                ]);
                (
                    operation_url(self.endpoint, "messages"),
                    json!({
                        "model": self.model, "max_tokens": 4096, "system": system,
                        "messages": [{"role": "user", "content": request.user_prompt}]
                    }),
                )
            }
            Gemini => {
                base_headers.push(("x-goog-api-key", key.as_str()));
                let endpoint = if self.endpoint.ends_with(":generateContent") {
                    self.endpoint.to_owned()
                } else {
                    let model = self.model.trim_start_matches("models/");
                    if model.is_empty()
                        || !model
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                    {
                        return Err(AiError::InvalidEndpoint);
                    }
                    operation_url(self.endpoint, &format!("models/{model}:generateContent"))
                };
                let mut body = json!({
                    "systemInstruction": {"parts": [{"text": system}]},
                    "contents": [{"role": "user", "parts": [{"text": request.user_prompt}]}]
                });
                if request.json_schema_hint.is_some() {
                    body["generationConfig"] = json!({"responseMimeType": "application/json"});
                }
                (endpoint, body)
            }
        };
        let fast_mechanism = self
            .fast_mode
            .then(|| cloud_fast_mode_support(self.kind, &endpoint, self.model))
            .and_then(|support| match support {
                FastModeSupport::Supported(mechanism) => Some(mechanism),
                FastModeSupport::Unsupported(_) => None,
            });
        let response = if let Some(mechanism) = fast_mechanism {
            let mut fast_headers = base_headers.clone();
            let mut fast_body = base_body.clone();
            match mechanism {
                FastModeMechanism::OpenAiPriorityTier | FastModeMechanism::XaiPriorityTier => {
                    fast_body["service_tier"] = json!("priority");
                }
                FastModeMechanism::AnthropicFastSpeed => {
                    fast_headers.push(("anthropic-beta", "fast-mode-2026-02-01"));
                    fast_body["speed"] = json!("fast");
                }
                FastModeMechanism::GeminiPriorityTier => {
                    fast_body["serviceTier"] = json!("priority");
                }
                _ => {}
            }
            match self
                .transport
                .post_with_status(&endpoint, &fast_headers, &fast_body)
            {
                Ok(value) => value,
                Err(HttpError::Status(400 | 403 | 422)) => self
                    .transport
                    .post_with_status(&endpoint, &base_headers, &base_body)
                    .map_err(AiError::from)?,
                Err(error) => return Err(AiError::from(error)),
            }
        } else {
            self.transport
                .post_with_status(&endpoint, &base_headers, &base_body)
                .map_err(AiError::from)?
        };
        let text = match self.kind {
            OpenAi | OpenAiCompatible => response["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            Anthropic => text_parts(&response["content"], |part| part["type"] == "text"),
            Gemini => text_parts(&response["candidates"][0]["content"]["parts"], |part| {
                part["thought"] != true
            }),
        };
        completion(text)
    }
}

pub struct OllamaProvider<'a, T = CurlTransport> {
    endpoint: &'a str,
    model: &'a str,
    enabled: bool,
    fast_mode: bool,
    transport: T,
}

impl<'a, T> OllamaProvider<'a, T> {
    pub fn new(endpoint: &'a str, model: &'a str, enabled: bool, transport: T) -> Self {
        Self {
            endpoint,
            model,
            enabled,
            fast_mode: true,
            transport,
        }
    }

    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }
}

impl<T: HttpTransport> AiProvider for OllamaProvider<'_, T> {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        if !self.enabled {
            return Err(AiError::ProviderDisabled);
        }
        let endpoint = operation_url(self.endpoint, "api/chat");
        let headers = [("Content-Type", "application/json")];
        let mut base_body = json!({
            "model": self.model, "stream": false,
            "messages": messages(request.system_with_hint(), &request.user_prompt)
        });
        if request.json_schema_hint.is_some() {
            base_body["format"] = json!("json");
        }
        let think_value = self
            .fast_mode
            .then(|| ollama_fast_mode_support(self.model))
            .and_then(|support| match support {
                FastModeSupport::Supported(FastModeMechanism::OllamaDisableThinking) => {
                    Some(json!(false))
                }
                FastModeSupport::Supported(FastModeMechanism::OllamaLowThinking) => {
                    Some(json!("low"))
                }
                _ => None,
            });
        let response = if let Some(think) = think_value {
            let mut fast_body = base_body.clone();
            fast_body["think"] = think;
            match self
                .transport
                .post_with_status(&endpoint, &headers, &fast_body)
            {
                Ok(value) => value,
                Err(HttpError::Status(400 | 422)) => self
                    .transport
                    .post_with_status(&endpoint, &headers, &base_body)
                    .map_err(AiError::from)?,
                Err(error) => return Err(AiError::from(error)),
            }
        } else {
            self.transport
                .post_with_status(&endpoint, &headers, &base_body)
                .map_err(AiError::from)?
        };
        completion(
            response["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    }
}

fn messages(system: String, user: &str) -> Value {
    json!([{"role": "system", "content": system}, {"role": "user", "content": user}])
}

fn operation_url(base: &str, operation: &str) -> String {
    let base = base.trim_end_matches('/');
    if base
        .strip_suffix(operation)
        .is_some_and(|prefix| prefix.ends_with('/'))
    {
        base.to_owned()
    } else {
        format!("{base}/{operation}")
    }
}

fn text_parts(parts: &Value, include: impl Fn(&Value) -> bool) -> String {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| include(part))
        .filter_map(|part| part["text"].as_str())
        .collect()
}

pub(crate) fn completion(text: String) -> Result<AiResponse, AiError> {
    if text.trim().is_empty() {
        return Err(AiError::InvalidResponse);
    }
    Ok(AiResponse { text })
}
