# notes-ai

Pass an `AiRoutingConfig` and transport to `AiRouter::new`, then pass the router to
`ViewSpecCompiler::new`. A task-specific route takes precedence over the configured
default. With no configured provider or a cloud route without a key, the router uses
`MockAiProvider` for compiler requests. Disabled Ollama and provider failures are not
silently replaced with another provider.

- Cloud BYOK accepts HTTPS API bases (including the version, e.g. `https://api.openai.com/v1`)
  or complete operation URLs. Prefer the API-key environment variable: the domain config
  serializes inline keys. The default native HTTP transport uses `curl` on PATH and keeps
  headers and the JSON body off its argument list. WASM needs an injected transport.
- Ollama uses `/api/chat` and stays off unless explicitly enabled.
- Desktop CLI routes use the installed Claude Code, Codex, [Grok Build](https://docs.grok.com/build/cli/headless-scripting),
  or OpenCode executable. Only configure trusted binaries and extra arguments. The
  configured CLI may retain or transmit prompt text under its own policies; these
  adapters are not a sandbox. CLI adapters are unavailable on WASM.
- `AiRoutingConfig.fast_mode` defaults to `true`, enabling each provider's native fast mode
  whenever the selected model is compatible (OpenAI/xAI/Gemini priority tier, Anthropic/Claude
  fast mode, Codex fast service tier, Ollama thinking reduction) and falling back once to
  standard speed when a provider rejects the fast-mode option.
- The offline provider is a demonstration, not general natural-language understanding.
  Live providers receive the note and selected-text context, but only validated declarative
  View Specs are returned. Suggestions do not pin a view; updates preserve its identity
  and pin state. No code or note edit is executed by the compiler.

Run the adapter and compiler tests offline with `cargo test -p notes-ai --offline`.
