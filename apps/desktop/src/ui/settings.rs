use gpui::{Context, PathPromptOptions, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputState},
};
use notes_domain::{CloudProviderKind, DesktopCli, ProviderConfig, TaskCategory};

use super::{Editor, InputEntity, field, report, theme};

const TASKS: [(Option<TaskCategory>, &str); 6] = [
    (None, "Default"),
    (Some(TaskCategory::Suggestion), "Suggestions"),
    (Some(TaskCategory::ViewCompilation), "Compilation"),
    (Some(TaskCategory::DriftRecompilation), "Drift"),
    (Some(TaskCategory::ViewRefinement), "Refinement"),
    (Some(TaskCategory::NoteDisambiguation), "Disambiguation"),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fallback,
    Cloud(CloudProviderKind),
    Ollama,
    Cli(DesktopCli),
}

const PROVIDERS: [(Kind, &str); 10] = [
    (Kind::Fallback, "Fallback"),
    (Kind::Cloud(CloudProviderKind::OpenAi), "OpenAI"),
    (Kind::Cloud(CloudProviderKind::Anthropic), "Anthropic"),
    (Kind::Cloud(CloudProviderKind::Gemini), "Gemini"),
    (
        Kind::Cloud(CloudProviderKind::OpenAiCompatible),
        "Compatible",
    ),
    (Kind::Ollama, "Ollama"),
    (Kind::Cli(DesktopCli::Claude), "Claude"),
    (Kind::Cli(DesktopCli::Codex), "Codex"),
    (Kind::Cli(DesktopCli::Grok), "Grok"),
    (Kind::Cli(DesktopCli::OpenCode), "OpenCode"),
];

pub(super) struct Settings {
    task: Option<TaskCategory>,
    provider: Kind,
    enabled: bool,
    endpoint: InputEntity,
    model: InputEntity,
    key: InputEntity,
    sync_key: InputEntity,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Editor>) -> Self {
        Self {
            task: None,
            provider: Kind::Fallback,
            enabled: false,
            endpoint: field("Provider endpoint URL", window, cx),
            model: field("Model name", window, cx),
            sync_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Shared sync key (64 hex digits)")
                    .masked(true)
            }),
            key: field("API key environment variable", window, cx),
        }
    }
}

impl Editor {
    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        if self.show_settings {
            self.load_route(window, cx);
        }
        cx.notify();
    }

    fn load_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = &self.state.settings;
        let route = match self.settings.task {
            Some(task) => config.routes.get(&task),
            None => config.default_provider.as_ref(),
        };
        let (kind, endpoint, model, key, enabled) = match route {
            Some(ProviderConfig::CloudByok {
                kind,
                endpoint,
                model,
                api_key_env,
                ..
            }) => (
                Kind::Cloud(*kind),
                endpoint.as_str(),
                model.as_str(),
                api_key_env.as_str(),
                false,
            ),
            Some(ProviderConfig::Ollama {
                endpoint,
                model,
                enabled,
            }) => (
                Kind::Ollama,
                endpoint.as_str(),
                model.as_str(),
                "",
                *enabled,
            ),
            Some(ProviderConfig::DesktopCli { cli, model, .. }) => (
                Kind::Cli(*cli),
                "",
                model.as_deref().unwrap_or_default(),
                "",
                false,
            ),
            None => (Kind::Fallback, "", "", "", false),
        };
        self.settings.provider = kind;
        self.settings.enabled = enabled;
        for (input, value) in [
            (&self.settings.endpoint, endpoint),
            (&self.settings.model, model),
            (&self.settings.key, key),
        ] {
            input.update(cx, |input, cx| {
                input.set_value(value.to_owned(), window, cx)
            });
        }
    }

    fn choose_provider(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.provider = kind;
        self.settings.enabled = false;
        let (endpoint, key) = match kind {
            Kind::Cloud(CloudProviderKind::OpenAi) => (
                "https://api.openai.com/v1/chat/completions",
                "OPENAI_API_KEY",
            ),
            Kind::Cloud(CloudProviderKind::Anthropic) => {
                ("https://api.anthropic.com/v1/messages", "ANTHROPIC_API_KEY")
            }
            Kind::Cloud(CloudProviderKind::Gemini) => (
                "https://generativelanguage.googleapis.com/v1beta",
                "GEMINI_API_KEY",
            ),
            Kind::Ollama => ("http://localhost:11434", ""),
            _ => ("", ""),
        };
        self.settings
            .endpoint
            .update(cx, |input, cx| input.set_value(endpoint, window, cx));
        self.settings
            .key
            .update(cx, |input, cx| input.set_value(key, window, cx));
        self.settings
            .model
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn save_route(&mut self, cx: &mut Context<Self>) {
        let form = &self.settings;
        let endpoint = form.endpoint.read(cx).value().trim().to_string();
        let model = form.model.read(cx).value().trim().to_string();
        let key = form.key.read(cx).value().trim().to_string();
        let route = match form.provider {
            Kind::Fallback => None,
            Kind::Cloud(kind)
                if endpoint.starts_with("https://")
                    && !model.is_empty()
                    && !key.is_empty()
                    && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') =>
            {
                Some(ProviderConfig::CloudByok {
                    kind,
                    endpoint,
                    model,
                    api_key_env: key,
                    inline_api_key: None,
                })
            }
            Kind::Ollama
                if (endpoint.starts_with("http://") || endpoint.starts_with("https://"))
                    && !model.is_empty() =>
            {
                Some(ProviderConfig::Ollama {
                    endpoint,
                    model,
                    enabled: form.enabled,
                })
            }
            Kind::Cli(cli) => Some(ProviderConfig::DesktopCli {
                cli,
                model: (!model.is_empty()).then_some(model),
                extra_args: vec![],
            }),
            _ => {
                self.status = "Enter a valid endpoint, model, and API key environment variable where required.".into();
                cx.notify();
                return;
            }
        };
        let mut config = self.state.settings.clone();
        match (form.task, route) {
            (None, route) => config.default_provider = route,
            (Some(task), Some(route)) => {
                config.routes.insert(task, route);
            }
            (Some(task), None) => {
                config.routes.remove(&task);
            }
        }
        report(
            &mut self.status,
            self.state.save_settings(config),
            "Routing saved locally",
        );
        cx.notify();
    }

    fn sync_bundle(&mut self, import: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.settings.sync_key.read(cx).value();
        let mut key = [0; 32];
        let text = text.trim();
        if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            self.status = "Enter a shared sync key with 64 hexadecimal digits.".into();
            cx.notify();
            return;
        }
        for (byte, pair) in key.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
        }
        self.settings
            .sync_key
            .update(cx, |input, cx| input.set_value("", window, cx));
        let open = import.then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import Encrypted Sync Bundle".into()),
            })
        });
        let save = (!import).then(|| {
            let dir = std::env::current_dir().unwrap_or_else(|_| ".".into());
            cx.prompt_for_new_path(&dir, Some("Dendrite.sync.json"))
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = if let Some(open) = open {
                open.await.map(|result| {
                    result.map(|paths| paths.and_then(|paths| paths.into_iter().next()))
                })
            } else {
                save.expect("export opens a save picker").await
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Ok(Some(path))) if this.flush_editor(cx) => {
                        if import {
                            let result = this.state.import_sync(&path, &key);
                            if let Some(count) =
                                report(&mut this.status, result, "Sync bundle merged")
                            {
                                this.load_editor(window, cx);
                                this.status =
                                    format!("Sync bundle merged ({count} new operations)").into();
                            }
                        } else {
                            report(
                                &mut this.status,
                                this.state.export_sync(&path, &key),
                                "Encrypted sync bundle exported",
                            );
                        }
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => this.status = error.to_string().into(),
                    Err(_) => this.status = "Sync file picker closed".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn settings_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let form = &self.settings;
        let subtle = theme::subtle_button(cx);
        div()
            .w_full()
            .max_w(px(theme::SETTINGS_MAX_WIDTH))
            .mx_auto()
            .px_8()
            .py_6()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .pb_3()
                    .border_b_1()
                    .border_color(theme::rule())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_semibold()
                            .text_color(theme::ink())
                            .child("Settings"),
                    )
                    .child(
                        Button::new("settings-back")
                            .label("Back to note")
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
                            ),
                    ),
            )
            // Section 1: AI Routing & Providers
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme::ink())
                                    .child("AI routing and providers"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::muted())
                                    .child("Configured providers receive note text only when invoked. API keys are read from environment variables."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme::muted())
                                    .child("Task"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                TASKS.into_iter().map(|(task, label)| {
                                    let active = form.task == task;
                                    Button::new(SharedString::from(format!("task-{label}")))
                                        .label(label)
                                        .custom(theme::pill_button(active, cx))
                                        .small()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.settings.task = task;
                                            this.load_route(window, cx);
                                            cx.notify();
                                        }))
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme::muted())
                                    .child("Provider"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                PROVIDERS.into_iter().map(|(kind, label)| {
                                    let active = form.provider == kind;
                                    Button::new(SharedString::from(format!("provider-{label}")))
                                        .label(label)
                                        .custom(theme::pill_button(active, cx))
                                        .small()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.choose_provider(kind, window, cx)
                                        }))
                                }),
                            )),
                    )
                    .when(form.provider != Kind::Fallback, |section| {
                        section.child(labeled_field("Model", &form.model))
                    })
                    .when(
                        matches!(form.provider, Kind::Cloud(_) | Kind::Ollama),
                        |section| section.child(labeled_field("Endpoint URL", &form.endpoint)),
                    )
                    .when(matches!(form.provider, Kind::Cloud(_)), |section| {
                        section.child(labeled_field("API key environment variable", &form.key))
                    })
                    .when(form.provider == Kind::Ollama, |section| {
                        section.child(
                            Checkbox::new("ollama-opt-in")
                                .label("Enable Ollama")
                                .checked(form.enabled)
                                .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                    this.settings.enabled = *enabled;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div().pt_1().child(
                            Button::new("save-route")
                                .label("Save route")
                                .primary()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.save_route(cx))),
                        ),
                    ),
            )
            // Section 2: Code Execution
            .child(
                div()
                    .pt_5()
                    .border_t_1()
                    .border_color(theme::rule())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(theme::ink())
                            .child("Code execution"),
                    )
                    .child(
                        Checkbox::new("bash-opt-in")
                            .label("Allow Desktop Bash Execution")
                            .checked(self.state.allow_bash().unwrap_or(false))
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                report(
                                    &mut this.status,
                                    this.state.set_allow_bash(*enabled),
                                    "Execution preference saved",
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::muted())
                            .child("JavaScript blocks run sandboxed. Bash runs directly on macOS/Unix with your account permissions; only run code you trust."),
                    ),
            )
            // Section 3: Encrypted Local Sync
            .child(
                div()
                    .pt_5()
                    .border_t_1()
                    .border_color(theme::rule())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme::ink())
                                    .child("Encrypted local sync"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::muted())
                                    .child("Use the same 64-hex shared key on both devices. Importing can replace or remove conflicting notes; only import from trusted peers."),
                            ),
                    )
                    .child(labeled_field("Shared sync key", &form.sync_key))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("export-sync")
                                    .label("Export encrypted bundle")
                                    .custom(subtle)
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.sync_bundle(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("import-sync")
                                    .label("Import and merge")
                                    .custom(subtle)
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.sync_bundle(true, window, cx)
                                    })),
                            ),
                    ),
            )
    }
}

fn labeled_field(label: &'static str, input: &InputEntity) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(theme::ink_2())
                .child(label),
        )
        .child(Input::new(input).small())
}
