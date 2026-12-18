use serde_json::{Value, json};

use crate::{AiError, AiProvider, AiRequest, AiResponse, CloudProviderKind};

pub trait HttpTransport {
    fn post(
        &self,
        endpoint: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AiError>;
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
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
            return Err(AiError::InvalidEndpoint);
        }

        // Send credentials and note text over stdin, not in process arguments or diagnostics.
        fn option(name: &str, value: &str) -> Result<String, AiError> {
            if value.chars().any(char::is_control) {
                return Err(AiError::TransportFailed);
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
                "--fail",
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
            .map_err(|_| AiError::TransportFailed)?;
        let write = child
            .stdin
            .take()
            .ok_or(AiError::TransportFailed)?
            .write_all(config.as_bytes());
        let output = child
            .wait_with_output()
            .map_err(|_| AiError::TransportFailed)?;
        write.map_err(|_| AiError::TransportFailed)?;
        if !output.status.success() {
            return Err(AiError::TransportFailed);
        }
        serde_json::from_slice(&output.stdout).map_err(|_| AiError::InvalidResponse)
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
            transport,
        }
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
        let mut headers = vec![("Content-Type", "application/json")];
        let bearer;
        let (endpoint, body) = match self.kind {
            OpenAi | OpenAiCompatible => {
                bearer = format!("Bearer {key}");
                headers.push(("Authorization", &bearer));
                (
                    operation_url(self.endpoint, "chat/completions"),
                    json!({
                        "model": self.model, "messages": messages(system, &request.user_prompt)
                    }),
                )
            }
            Anthropic => {
                headers.extend([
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
                headers.push(("x-goog-api-key", key.as_str()));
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
        let response = self.transport.post(&endpoint, &headers, &body)?;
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
    transport: T,
}

impl<'a, T> OllamaProvider<'a, T> {
    pub fn new(endpoint: &'a str, model: &'a str, enabled: bool, transport: T) -> Self {
        Self {
            endpoint,
            model,
            enabled,
            transport,
        }
    }
}

impl<T: HttpTransport> AiProvider for OllamaProvider<'_, T> {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        if !self.enabled {
            return Err(AiError::ProviderDisabled);
        }
        let mut body = json!({
            "model": self.model, "stream": false,
            "messages": messages(request.system_with_hint(), &request.user_prompt)
        });
        if request.json_schema_hint.is_some() {
            body["format"] = json!("json");
        }
        let response = self.transport.post(
            &operation_url(self.endpoint, "api/chat"),
            &[("Content-Type", "application/json")],
            &body,
        )?;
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
