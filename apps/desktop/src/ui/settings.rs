use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, PathPromptOptions, SharedString, Subscription, Task, Window,
    div, prelude::*, px,
};
use gpui_component::{
    IndexPath, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use notes_ai::{
    FastModeSupport, cli_fast_mode_support, cloud_fast_mode_support, ollama_fast_mode_support,
};
use notes_context::{Exec, SystemExec};
use notes_domain::{AiRoutingConfig, CloudProviderKind, DesktopCli, ProviderConfig, TaskCategory};
use notes_i18n::{Language, LanguagePreference, t};

use super::{Editor, InputEntity, field, report, theme};

type ModelDropdown = SelectState<SearchableVec<ModelItem>>;
type EffortDropdown = SelectState<SearchableVec<EffortItem>>;
type ProviderDropdown = SelectState<SearchableVec<ProviderItem>>;

/// Why the current route form can't be saved yet. Stored as a variant, not text, so the
/// message is translated when it is rendered.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RouteHint {
    CloudFieldsMissing,
    OllamaFieldsMissing,
}

impl RouteHint {
    fn label(self) -> String {
        match self {
            Self::CloudFieldsMissing => t!("settings.routing.hint_cloud"),
            Self::OllamaFieldsMissing => t!("settings.routing.hint_ollama"),
        }
    }
}

const CUSTOM_MODEL: &str = "Custom model…";

const TASKS: [Option<TaskCategory>; 6] = [
    None,
    Some(TaskCategory::Suggestion),
    Some(TaskCategory::ViewCompilation),
    Some(TaskCategory::DriftRecompilation),
    Some(TaskCategory::ViewRefinement),
    Some(TaskCategory::NoteDisambiguation),
];

/// Translated name of a task chip. Looked up at render time, never cached.
fn task_label(task: Option<TaskCategory>) -> String {
    match task {
        None => t!("settings.task.default"),
        Some(TaskCategory::Suggestion) => t!("settings.task.suggestions"),
        Some(TaskCategory::ViewCompilation) => t!("settings.task.compilation"),
        Some(TaskCategory::DriftRecompilation) => t!("settings.task.drift"),
        Some(TaskCategory::ViewRefinement) => t!("settings.task.refinement"),
        Some(TaskCategory::NoteDisambiguation) => t!("settings.task.disambiguation"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Fallback,
    Cloud(CloudProviderKind),
    Ollama,
    Cli(DesktopCli),
}

pub(super) const PROVIDERS: [(Kind, &str); 11] = [
    (Kind::Fallback, "Fallback"),
    (Kind::Cloud(CloudProviderKind::OpenAi), "OpenAI"),
    (Kind::Cloud(CloudProviderKind::Anthropic), "Anthropic"),
    (Kind::Cloud(CloudProviderKind::Gemini), "Gemini"),
    (
        Kind::Cloud(CloudProviderKind::OpenAiCompatible),
        "Compatible",
    ),
    (Kind::Ollama, "Ollama"),
    (Kind::Cli(DesktopCli::Agy), "AGY CLI"),
    (Kind::Cli(DesktopCli::Claude), "Claude CLI"),
    (Kind::Cli(DesktopCli::Codex), "Codex CLI"),
    (Kind::Cli(DesktopCli::Grok), "Grok CLI"),
    (Kind::Cli(DesktopCli::OpenCode), "OpenCode CLI"),
];

/// Binary each desktop CLI provider spawns; used to detect whether it is installed.
pub(super) fn cli_binary(cli: DesktopCli) -> &'static str {
    match cli {
        DesktopCli::Agy => "agy",
        DesktopCli::Claude => "claude",
        DesktopCli::Codex => "codex",
        DesktopCli::Grok => "grok",
        DesktopCli::OpenCode => "opencode",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CliAvailability {
    /// Detection has not finished yet; the option stays selectable.
    Checking,
    Installed,
    Missing,
}

/// A provider option. Desktop CLIs carry an installed tag; missing ones render
/// muted and are rejected on confirm (this gpui-component has no per-item disable).
#[derive(Clone)]
struct ProviderItem {
    kind: Kind,
    /// Stable identifier (the `PROVIDERS` name); the translated label is computed on demand.
    value: SharedString,
    availability: Option<CliAvailability>,
}

impl ProviderItem {
    fn label(&self) -> String {
        provider_label(self.kind)
    }

    fn tag(&self) -> Option<AnyElement> {
        let (text, installed) = match self.availability? {
            CliAvailability::Installed => (t!("settings.provider.installed"), true),
            CliAvailability::Missing => (t!("settings.provider.not_installed"), false),
            CliAvailability::Checking => return None,
        };
        Some(
            div()
                .flex_none()
                .px_1p5()
                .rounded(px(theme::RADIUS_PILL))
                .text_size(px(theme::TEXT_UI_TINY))
                .when(installed, |tag| {
                    tag.bg(theme::tint_warm())
                        .border_1()
                        .border_color(theme::tint_warm_border())
                        .text_color(theme::claude_warm())
                })
                .when(!installed, |tag| {
                    tag.bg(theme::surface_subtle())
                        .text_color(theme::ink_subtle())
                })
                .child(text)
                .into_any_element(),
        )
    }

    fn row(&self) -> AnyElement {
        div()
            .when(self.availability == Some(CliAvailability::Missing), |row| {
                row.text_color(theme::ink_subtle())
            })
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().min_w_0().truncate().child(self.label()))
            .children(self.tag())
            .into_any_element()
    }
}

impl SelectItem for ProviderItem {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        let label = self.label();
        match self.availability {
            Some(CliAvailability::Installed) => {
                t!("settings.provider.installed_suffix", provider = label).into()
            }
            Some(CliAvailability::Missing) => {
                t!("settings.provider.missing_suffix", provider = label).into()
            }
            _ => label.into(),
        }
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(self.row())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.row()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        self.label().to_lowercase().contains(&query.to_lowercase())
    }
}

fn provider_items(installed: Option<&[DesktopCli]>) -> Vec<ProviderItem> {
    PROVIDERS
        .iter()
        .map(|(kind, id)| ProviderItem {
            kind: *kind,
            value: SharedString::from(*id),
            availability: match kind {
                Kind::Cli(cli) => Some(match installed {
                    None => CliAvailability::Checking,
                    Some(found) if found.contains(cli) => CliAvailability::Installed,
                    Some(_) => CliAvailability::Missing,
                }),
                _ => None,
            },
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReasoningEffort {
    Default,
    Low,
    Medium,
    High,
}

/// Effort levels with their stable identifiers (the dropdown value); labels are translated
/// at render time through [`ReasoningEffort::menu_label`].
const REASONING_EFFORTS: [(ReasoningEffort, &str); 4] = [
    (ReasoningEffort::Default, "Default"),
    (ReasoningEffort::Low, "Low (fastest)"),
    (ReasoningEffort::Medium, "Medium"),
    (ReasoningEffort::High, "High"),
];

/// Dropdown row for a reasoning effort level.
#[derive(Clone)]
struct EffortItem {
    effort: ReasoningEffort,
    value: SharedString,
}

impl SelectItem for EffortItem {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.effort.menu_label().into()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }
}

/// Dropdown row for a model. The custom-model sentinel is shown translated; every other
/// value is a model identifier and is shown as-is.
#[derive(Clone)]
struct ModelItem(SharedString);

impl SelectItem for ModelItem {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        if self.0.as_ref() == CUSTOM_MODEL {
            t!("settings.model.custom").into()
        } else {
            self.0.clone()
        }
    }

    fn value(&self) -> &SharedString {
        &self.0
    }
}

impl ReasoningEffort {
    /// Compact name used in the routing status line ("Reasoning High").
    fn short_label(self) -> String {
        match self {
            Self::Default => t!("settings.effort.default"),
            Self::Low => t!("settings.effort.low"),
            Self::Medium => t!("settings.effort.medium"),
            Self::High => t!("settings.effort.high"),
        }
    }

    /// Name shown in the reasoning-effort dropdown.
    fn menu_label(self) -> String {
        match self {
            Self::Low => t!("settings.effort.low_fastest"),
            other => other.short_label(),
        }
    }

    fn from_label(label: &str) -> Self {
        REASONING_EFFORTS
            .iter()
            .find(|(_, candidate)| *candidate == label)
            .map_or(Self::Default, |(effort, _)| *effort)
    }

    fn index(self) -> usize {
        REASONING_EFFORTS
            .iter()
            .position(|(effort, _)| *effort == self)
            .unwrap_or(0)
    }

    pub(super) fn to_extra_args(self, cli: DesktopCli) -> Vec<String> {
        let level = match self {
            Self::Default => return Vec::new(),
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        };
        match cli {
            DesktopCli::Codex => vec!["-c".into(), format!("model_reasoning_effort=\"{level}\"")],
            DesktopCli::Agy | DesktopCli::Grok => vec!["--effort".into(), level.into()],
            DesktopCli::Claude | DesktopCli::OpenCode => Vec::new(),
        }
    }

    fn from_extra_args(cli: DesktopCli, extra_args: &[String]) -> Self {
        let parse_level = |value: &str| match value.trim().trim_matches('"') {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        };
        match cli {
            DesktopCli::Codex => {
                for pair in extra_args.windows(2) {
                    if pair[0] == "-c"
                        && let Some(raw) = pair[1].strip_prefix("model_reasoning_effort=")
                        && let Some(effort) = parse_level(raw)
                    {
                        return effort;
                    }
                }
                Self::Default
            }
            DesktopCli::Agy | DesktopCli::Grok => {
                for pair in extra_args.windows(2) {
                    if pair[0] == "--effort"
                        && let Some(effort) = parse_level(&pair[1])
                    {
                        return effort;
                    }
                }
                for arg in extra_args {
                    if let Some(raw) = arg.strip_prefix("--effort=")
                        && let Some(effort) = parse_level(raw)
                    {
                        return effort;
                    }
                }
                Self::Default
            }
            DesktopCli::Claude | DesktopCli::OpenCode => Self::Default,
        }
    }
}

pub(super) fn preset_models(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Fallback | Kind::Cloud(CloudProviderKind::OpenAiCompatible) => &[],
        Kind::Cloud(CloudProviderKind::OpenAi) => &[
            "gpt-6.3-astra",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-sol",
            "gpt-6-luna",
            "o4-mini",
        ],
        Kind::Cloud(CloudProviderKind::Anthropic) => &[
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
            "claude-fable-5-2",
            "claude-opus-5",
            "claude-sonnet-5",
        ],
        Kind::Cloud(CloudProviderKind::Gemini) => &[
            "gemini-4-carbon",
            "gemini-4-argon",
            "gemini-4-hydrogen",
            "gemini-4-neon",
            "gemini-3.8-flash",
            "gemini-3.7-flash",
            "gemini-3.5-flash-lite",
        ],
        Kind::Ollama => &[
            "qwen3:8b",
            "qwen3-coder:30b",
            "llama4:16x17b",
            "llama3.3",
            "deepseek-r1:8b",
            "gemma3:12b",
            "gpt-oss:20b",
        ],
        Kind::Cli(DesktopCli::Agy) => &[
            "default",
            "gemini-4-neon-high",
            "gemini-4-neon-xhigh",
            "gemini-4-neon-medium",
            "gemini-4-neon-low",
            "gemini-4-carbon-medium",
            "gemini-4-carbon-high",
            "gemini-4-carbon-low",
            "gemini-helium-high",
            "gemini-helium-xhigh",
            "gemini-helium-medium",
            "gemini-helium-low",
            "gemini-4-hydrogen-high",
            "gemini-4-hydrogen-xhigh",
            "gemini-4-hydrogen-medium",
            "gemini-4-hydrogen-low",
            "gemini-pro-orchestrator-neon",
            "gemini-pro-orchestrator",
            "claude-opus-5-5-low",
            "claude-opus-5-5-medium",
            "claude-opus-5-5-high",
            "claude-sonnet-5-5-low",
            "claude-sonnet-5-5-medium",
            "claude-sonnet-5-5-high",
        ],
        Kind::Cli(DesktopCli::Claude) => &[
            "default",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
            "claude-fable-5-2",
        ],
        Kind::Cli(DesktopCli::Codex) => &[
            "gpt-6.3-astra",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
        ],
        Kind::Cli(DesktopCli::Grok) => &[
            "default",
            "grok-4.7",
            "grok-4.6",
            "grok-4.5",
            "composer-2.5",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "gemini-4-neon",
            "gpt-6.2-sol",
        ],
        Kind::Cli(DesktopCli::OpenCode) => &[
            "default",
            "opencode/big-pickle",
            "opencode/deepseek-v4.1-flash-free",
            "opencode/flint-v1.1-free",
            "opencode/hy4-flash-free",
            "opencode/iceman-free",
            "opencode/mimo-v2.6-flash-free",
            "opencode/muse-ember-1.1-free",
            "opencode/nemotron-3.5-lightning-free",
            "opencode/nemotron-3.5-super-vl-free",
            "opencode/subq-savant-1.4-free",
        ],
    }
}

fn fast_mode_status_text(
    kind: Kind,
    endpoint: &str,
    model: &str,
    fast_mode_enabled: bool,
) -> Option<String> {
    if kind == Kind::Fallback {
        return None;
    }
    if !fast_mode_enabled {
        return Some(t!("settings.fast_mode.off"));
    }
    let support = match kind {
        Kind::Fallback => return None,
        Kind::Cloud(cloud_kind) => cloud_fast_mode_support(cloud_kind, endpoint, model),
        Kind::Ollama => ollama_fast_mode_support(model),
        Kind::Cli(cli) => {
            let trimmed = model.trim();
            cli_fast_mode_support(
                cli,
                (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default"))
                    .then_some(trimmed),
            )
        }
    };
    Some(match support {
        FastModeSupport::Supported(mechanism) => {
            t!("settings.fast_mode.active", mechanism = mechanism.label())
        }
        FastModeSupport::Unsupported(reason) => {
            t!("settings.fast_mode.not_applied", reason = reason)
        }
    })
}

/// Compact `model · tool · reasoning` label for the sidebar footer, derived from
/// the persisted routing config so it stays correct before settings are opened.
pub(super) fn routing_status_text(config: &AiRoutingConfig) -> String {
    let provider = config
        .default_provider
        .as_ref()
        .or_else(|| config.routes.values().next());
    let Some(provider) = provider else {
        return t!("settings.routing.status_none");
    };
    t!(
        "settings.routing.status",
        model = provider_model(provider),
        tool = provider_label(provider_kind(provider)),
        effort = provider_reasoning(provider).short_label(),
    )
}

pub(super) fn provider_kind(config: &ProviderConfig) -> Kind {
    match config {
        ProviderConfig::CloudByok { kind, .. } => Kind::Cloud(*kind),
        ProviderConfig::Ollama { .. } => Kind::Ollama,
        ProviderConfig::DesktopCli { cli, .. } => Kind::Cli(*cli),
    }
}

/// Display name of a provider. Brand and CLI names stay as-is; generic words are translated.
pub(super) fn provider_label(kind: Kind) -> String {
    match kind {
        Kind::Fallback => t!("settings.provider.fallback"),
        Kind::Cloud(CloudProviderKind::OpenAiCompatible) => t!("settings.provider.compatible"),
        Kind::Cloud(CloudProviderKind::OpenAi) => "OpenAI".into(),
        Kind::Cloud(CloudProviderKind::Anthropic) => "Anthropic".into(),
        Kind::Cloud(CloudProviderKind::Gemini) => "Gemini".into(),
        Kind::Ollama => "Ollama".into(),
        Kind::Cli(DesktopCli::Agy) => "AGY CLI".into(),
        Kind::Cli(DesktopCli::Claude) => "Claude CLI".into(),
        Kind::Cli(DesktopCli::Codex) => "Codex CLI".into(),
        Kind::Cli(DesktopCli::Grok) => "Grok CLI".into(),
        Kind::Cli(DesktopCli::OpenCode) => "OpenCode CLI".into(),
    }
}

pub(super) fn provider_model(config: &ProviderConfig) -> String {
    let model = match config {
        ProviderConfig::CloudByok { model, .. } => model,
        ProviderConfig::Ollama { model, .. } => model,
        ProviderConfig::DesktopCli { model, .. } => {
            let trimmed = model.as_deref().unwrap_or_default().trim();
            return if trimmed.is_empty() {
                "default".into()
            } else {
                trimmed.to_owned()
            };
        }
    };
    let trimmed = model.trim();
    if trimmed.is_empty() {
        "—".into()
    } else {
        trimmed.to_owned()
    }
}

fn provider_reasoning(config: &ProviderConfig) -> ReasoningEffort {
    match config {
        ProviderConfig::DesktopCli {
            cli, extra_args, ..
        } => ReasoningEffort::from_extra_args(*cli, extra_args),
        _ => ReasoningEffort::Default,
    }
}

/// Endpoint and API-key environment variable a fresh route for `kind` starts with.
pub(super) fn default_endpoint_and_key(kind: Kind) -> (&'static str, &'static str) {
    match kind {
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
    }
}

/// What the machine offers right now: installed CLIs, a local Ollama, and cloud API keys
/// present in this process's environment (the same place cloud routes read them from).
#[derive(Clone, Debug, Default)]
pub(super) struct Detected {
    pub clis: Vec<DesktopCli>,
    pub ollama: bool,
    pub cloud_keys: Vec<CloudProviderKind>,
}

pub(super) struct Settings {
    task: Option<TaskCategory>,
    provider: Kind,
    enabled: bool,
    custom_model: bool,
    /// Desktop CLIs found on the login-shell PATH; `None` while detecting.
    installed_clis: Option<Vec<DesktopCli>>,
    /// Ollama binary and cloud API keys found by the same detection pass.
    pub(super) ollama_installed: bool,
    pub(super) cloud_keys: Vec<CloudProviderKind>,
    cli_detect_job: Option<Task<()>>,
    /// Why the current form can't be saved yet (shown inline instead of a toast).
    route_hint: Option<RouteHint>,
    provider_select: Entity<ProviderDropdown>,
    model_select: Entity<ModelDropdown>,
    effort_select: Entity<EffortDropdown>,
    endpoint: InputEntity,
    model: InputEntity,
    key: InputEntity,
    sync_key: InputEntity,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Editor>) -> Self {
        let provider_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(provider_items(None)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let model_select =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let effort_items = REASONING_EFFORTS
            .iter()
            .map(|(effort, id)| EffortItem {
                effort: *effort,
                value: SharedString::from(*id),
            })
            .collect::<Vec<_>>();
        let effort_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(effort_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });

        let endpoint = field(t!("settings.endpoint.placeholder"), window, cx);
        let model = field(t!("settings.model.placeholder"), window, cx);

        let key = field(t!("settings.api_key_env.label"), window, cx);
        // Text fields save when the user leaves them or presses Enter, so a
        // half-typed endpoint never overwrites a working route.
        let autosave_on_commit = |this: &mut Editor,
                                  _: &InputEntity,
                                  event: &InputEvent,
                                  window: &mut Window,
                                  cx: &mut Context<Editor>| {
            match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.autosave_route(window, cx);
                }
                _ => cx.notify(),
            }
        };

        let subscriptions = vec![
            cx.subscribe_in(&model, window, autosave_on_commit),
            cx.subscribe_in(&endpoint, window, autosave_on_commit),
            cx.subscribe_in(&key, window, autosave_on_commit),
            cx.subscribe_in(
                &provider_select,
                window,
                |this, _, event: &SelectEvent<SearchableVec<ProviderItem>>, window, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event
                        && let Some((kind, _)) = PROVIDERS
                            .iter()
                            .find(|(_, candidate)| *candidate == value.as_ref())
                        && *kind != this.settings.provider
                    {
                        if let Kind::Cli(cli) = kind
                            && this
                                .settings
                                .installed_clis
                                .as_ref()
                                .is_some_and(|found| !found.contains(cli))
                        {
                            this.reselect_current_provider(window, cx);
                            this.status.set_info(t!(
                                "settings.provider.not_installed_message",
                                provider = provider_label(*kind),
                                binary = cli_binary(*cli)
                            ));
                            cx.notify();
                            return;
                        }
                        this.choose_provider(*kind, window, cx);
                        this.autosave_route(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &effort_select,
                window,
                |this, _, event: &SelectEvent<SearchableVec<EffortItem>>, window, cx| {
                    if let SelectEvent::Confirm(Some(_)) = event {
                        this.autosave_route(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &model_select,
                window,
                |this, _, event: &SelectEvent<SearchableVec<ModelItem>>, window, cx| {
                    if let SelectEvent::Confirm(Some(selected)) = event {
                        if selected.as_ref() == CUSTOM_MODEL {
                            if !this.settings.custom_model {
                                this.settings.custom_model = true;
                                this.settings.model.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                            }
                        } else {
                            this.settings.custom_model = false;
                        }
                        this.autosave_route(window, cx);
                    }
                },
            ),
        ];

        Self {
            task: None,
            provider: Kind::Fallback,
            enabled: false,
            custom_model: false,
            installed_clis: None,
            ollama_installed: false,
            cloud_keys: Vec::new(),
            cli_detect_job: None,
            route_hint: None,
            provider_select,
            model_select,
            effort_select,
            endpoint,
            model,
            sync_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t!("settings.sync.key_placeholder"))
                    .masked(true)
            }),
            key,
            _subscriptions: subscriptions,
        }
    }
}

impl Editor {
    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        if self.show_settings {
            self.load_route(window, cx);
            self.detect_installed_clis(false, window, cx);
        } else {
            // Leaving the page commits a field that still has focus.
            self.autosave_route(window, cx);
            self.schedule_proactive_suggest(window, cx);
        }
        cx.notify();
    }

    /// Desktop CLIs found so far; `None` until the first detection pass finishes.
    pub(super) fn installed_clis(&self) -> Option<&[DesktopCli]> {
        self.settings.installed_clis.as_deref()
    }

    /// Looks up each desktop CLI (and Ollama) on the login-shell PATH plus cloud API keys
    /// in the background, refreshes the provider list's installed tags, then lets
    /// first-run auto-configuration pick a route. `fresh` re-resolves PATH so tools
    /// installed after launch are found.
    pub(super) fn detect_installed_clis(
        &mut self,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Tests must never probe the user's real machine.
        if cfg!(test) || self.settings.cli_detect_job.is_some() {
            return;
        }
        let existing = if fresh {
            None
        } else {
            self.context.exec.clone()
        };
        let executor = cx.background_executor().clone();
        self.settings.cli_detect_job = Some(cx.spawn_in(window, async move |this, cx| {
            let (exec, detected) = executor
                .spawn(async move {
                    let exec = existing.unwrap_or_else(|| {
                        let exec = Arc::new(SystemExec::discover());
                        // A re-check may follow a fresh install: keep CLI spawns in sync.
                        notes_ai::set_cli_search_path(exec.search_path());
                        exec
                    });
                    let clis: Vec<DesktopCli> = PROVIDERS
                        .iter()
                        .filter_map(|(kind, _)| match kind {
                            Kind::Cli(cli) => Some(*cli),
                            _ => None,
                        })
                        .filter(|cli| exec.which(cli_binary(*cli)).is_some())
                        .collect();
                    let cloud_keys = [
                        CloudProviderKind::Anthropic,
                        CloudProviderKind::OpenAi,
                        CloudProviderKind::Gemini,
                    ]
                    .into_iter()
                    .filter(|kind| {
                        let (_, key) = default_endpoint_and_key(Kind::Cloud(*kind));
                        std::env::var(key).is_ok_and(|value| !value.trim().is_empty())
                    })
                    .collect();
                    let detected = Detected {
                        clis,
                        ollama: exec.which("ollama").is_some(),
                        cloud_keys,
                    };
                    (exec, detected)
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.settings.cli_detect_job = None;
                if fresh {
                    editor.context.exec = Some(exec);
                } else {
                    editor.context.exec.get_or_insert(exec);
                }
                editor.settings.ollama_installed = detected.ollama;
                editor.settings.cloud_keys = detected.cloud_keys.clone();
                editor.apply_installed_clis(detected.clis.clone(), window, cx);
                editor.on_providers_detected(&detected, window, cx);
            });
        }));
    }

    fn apply_installed_clis(
        &mut self,
        installed: Vec<DesktopCli>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = provider_items(Some(&installed));
        self.settings.installed_clis = Some(installed);
        self.settings.provider_select.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(items), window, cx);
        });
        self.reselect_current_provider(window, cx);
        cx.notify();
    }

    fn reselect_current_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = PROVIDERS
            .iter()
            .position(|(candidate, _)| *candidate == self.settings.provider)
            .map(IndexPath::new);
        self.settings.provider_select.update(cx, |select, cx| {
            select.set_selected_index(selected, window, cx);
        });
    }

    fn sync_model_select(
        &mut self,
        kind: Kind,
        saved_model: Option<&str>,
        prefer_default_when_empty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == Kind::Fallback {
            self.settings.custom_model = false;
            self.settings.model_select.update(cx, |select, cx| {
                select.set_items(SearchableVec::new(Vec::new()), window, cx);
                select.set_selected_index(None, window, cx);
            });
            self.settings
                .model
                .update(cx, |input, cx| input.set_value("", window, cx));
            return;
        }

        let trimmed = saved_model.map(str::trim).unwrap_or("");
        let mut items: Vec<SharedString> = preset_models(kind)
            .iter()
            .map(|&m| SharedString::from(m))
            .collect();
        if kind == Kind::Cloud(CloudProviderKind::OpenAiCompatible) && !trimmed.is_empty() {
            items.push(SharedString::from(trimmed.to_owned()));
        }
        items.push(SharedString::from(CUSTOM_MODEL));

        let (selected_index, custom_model, custom_value) = if trimmed.is_empty() {
            let default_pos = prefer_default_when_empty
                .then(|| items.iter().position(|item| item.as_ref() == "default"))
                .flatten();
            if let Some(pos) = default_pos {
                (Some(IndexPath::new(pos)), false, String::new())
            } else if items.len() > 1 {
                (Some(IndexPath::new(0)), false, String::new())
            } else {
                (Some(IndexPath::new(0)), true, String::new())
            }
        } else if let Some(pos) = items
            .iter()
            .take(items.len() - 1)
            .position(|item| item.as_ref() == trimmed)
        {
            (Some(IndexPath::new(pos)), false, String::new())
        } else {
            (
                Some(IndexPath::new(items.len() - 1)),
                true,
                trimmed.to_owned(),
            )
        };

        self.settings.custom_model = custom_model;
        self.settings.model_select.update(cx, |select, cx| {
            let items: Vec<ModelItem> = items.into_iter().map(ModelItem).collect();
            select.set_items(SearchableVec::new(items), window, cx);
            select.set_selected_index(selected_index, window, cx);
        });
        self.settings
            .model
            .update(cx, |input, cx| input.set_value(custom_value, window, cx));
    }

    fn selected_model(&self, cx: &Context<Self>) -> String {
        if self.settings.custom_model {
            self.settings.model.read(cx).value().trim().to_string()
        } else {
            self.settings
                .model_select
                .read(cx)
                .selected_value()
                .filter(|value| value.as_ref() != CUSTOM_MODEL)
                .map(|value| value.trim().to_string())
                .unwrap_or_default()
        }
    }

    fn selected_effort(&self, cx: &Context<Self>) -> ReasoningEffort {
        self.settings
            .effort_select
            .read(cx)
            .selected_value()
            .map(|value| ReasoningEffort::from_label(value.as_ref()))
            .unwrap_or(ReasoningEffort::Default)
    }

    fn selected_fast_mode_status(&self, cx: &Context<Self>) -> Option<String> {
        let model = self.selected_model(cx);
        let endpoint = self.settings.endpoint.read(cx).value().trim().to_string();
        fast_mode_status_text(
            self.settings.provider,
            &endpoint,
            &model,
            self.state.settings.fast_mode,
        )
    }

    pub(super) fn load_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = &self.state.settings;
        let route = match self.settings.task {
            Some(task) => config.routes.get(&task),
            None => config.default_provider.as_ref(),
        };
        let (kind, endpoint, model, key, enabled, effort) = match route {
            Some(ProviderConfig::CloudByok {
                kind,
                endpoint,
                model,
                api_key_env,
                ..
            }) => (
                Kind::Cloud(*kind),
                endpoint.clone(),
                model.clone(),
                api_key_env.clone(),
                false,
                ReasoningEffort::Default,
            ),
            Some(ProviderConfig::Ollama {
                endpoint,
                model,
                enabled,
            }) => (
                Kind::Ollama,
                endpoint.clone(),
                model.clone(),
                String::new(),
                *enabled,
                ReasoningEffort::Default,
            ),
            Some(ProviderConfig::DesktopCli {
                cli,
                model,
                extra_args,
            }) => (
                Kind::Cli(*cli),
                String::new(),
                model.clone().unwrap_or_default(),
                String::new(),
                false,
                ReasoningEffort::from_extra_args(*cli, extra_args),
            ),
            None => (
                Kind::Fallback,
                String::new(),
                String::new(),
                String::new(),
                false,
                ReasoningEffort::Default,
            ),
        };
        self.settings.provider = kind;
        self.settings.enabled = enabled;
        self.settings.route_hint = None;
        // Placeholders are set at construction; refresh them so they follow the language.
        let placeholders = [
            (&self.settings.endpoint, t!("settings.endpoint.placeholder")),
            (&self.settings.model, t!("settings.model.placeholder")),
            (&self.settings.key, t!("settings.api_key_env.label")),
            (&self.settings.sync_key, t!("settings.sync.key_placeholder")),
        ];
        for (input, placeholder) in placeholders {
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
        let provider_index = PROVIDERS
            .iter()
            .position(|(candidate, _)| *candidate == kind)
            .map(IndexPath::new);
        self.settings.provider_select.update(cx, |select, cx| {
            select.set_selected_index(provider_index, window, cx);
        });
        self.settings.effort_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(effort.index())), window, cx);
        });
        for (input, value) in [
            (&self.settings.endpoint, endpoint),
            (&self.settings.key, key),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.sync_model_select(
            kind,
            (!model.is_empty()).then_some(model.as_str()),
            true,
            window,
            cx,
        );
    }

    fn choose_provider(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.provider = kind;
        self.settings.enabled = false;
        let (endpoint, key) = default_endpoint_and_key(kind);
        self.settings
            .endpoint
            .update(cx, |input, cx| input.set_value(endpoint, window, cx));
        self.settings
            .key
            .update(cx, |input, cx| input.set_value(key, window, cx));
        self.sync_model_select(kind, None, false, window, cx);
        self.settings.effort_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(0)), window, cx);
        });
        cx.notify();
    }

    /// Persists the route shown in the form as soon as it is complete. Incomplete
    /// input is left unsaved and explained inline; unchanged input is a no-op.
    fn autosave_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.selected_model(cx);
        let form = &self.settings;
        let endpoint = form.endpoint.read(cx).value().trim().to_string();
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
                model: (!model.is_empty() && model != "default").then_some(model),
                extra_args: self.selected_effort(cx).to_extra_args(cli),
            }),
            Kind::Cloud(_) => {
                self.settings.route_hint = Some(RouteHint::CloudFieldsMissing);
                cx.notify();
                return;
            }
            Kind::Ollama => {
                self.settings.route_hint = Some(RouteHint::OllamaFieldsMissing);
                cx.notify();
                return;
            }
        };
        let task = form.task;
        self.settings.route_hint = None;
        let mut config = self.state.settings.clone();
        match (task, route) {
            (None, route) => config.default_provider = route,
            (Some(task), Some(route)) => {
                config.routes.insert(task, route);
            }
            (Some(task), None) => {
                config.routes.remove(&task);
            }
        }
        if config == self.state.settings {
            cx.notify();
            return;
        }
        if report(
            &mut self.status,
            self.state.save_settings(config),
            t!("settings.routing.saved"),
        )
        .is_some()
        {
            if task.is_none() {
                self.mark_provider_chosen();
            }
            self.last_suggested = None;
            self.schedule_proactive_suggest(window, cx);
        }
        cx.notify();
    }

    fn sync_bundle(&mut self, import: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.settings.sync_key.read(cx).value();
        let mut key = [0; 32];
        let text = text.trim();
        if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            self.status.set_error(t!("settings.sync.key_invalid"));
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
                prompt: Some(t!("settings.sync.import_prompt").into()),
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
                            // `report` takes a `&'static str`; the merged count is the final text.
                            if let Some(count) = report(&mut this.status, result, "") {
                                this.load_editor(window, cx);
                                this.status
                                    .set_info(t!("settings.sync.merged", count = count));
                            }
                        } else {
                            report(
                                &mut this.status,
                                this.state.export_sync(&path, &key),
                                t!("settings.sync.exported"),
                            );
                        }
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => this.status.set_error(super::error_text::localize(&*error)),
                    Err(_) => this.status.set_info(t!("settings.sync.picker_closed")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Appearance: follow the system theme (default, like Obsidian/Notion) or force one.
    fn appearance_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = theme::preference();
        let option = |id: &'static str, label: String, value: theme::ThemePreference| {
            let selected = current == value;
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded(px(theme::RADIUS_SM))
                .cursor_pointer()
                .text_size(px(theme::TEXT_UI_SMALL))
                .text_color(if selected {
                    theme::ink()
                } else {
                    theme::ink_muted()
                })
                .when(selected, |tab| {
                    tab.bg(theme::segmented_thumb())
                        .shadow(theme::shadow_chip())
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_theme(value, window, cx);
                }))
                .child(label)
        };
        div()
            .w_full()
            .bg(theme::canvas())
            .border_1()
            .border_color(theme::border_subtle())
            .rounded(px(theme::RADIUS_LG))
            .shadow(theme::shadow_chip())
            .p_5()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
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
                            .child(t!("settings.appearance.title")),
                    )
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI_SMALL))
                            .text_color(theme::ink_muted())
                            .child(t!("settings.appearance.description")),
                    ),
            )
            .child(
                div()
                    .p_0p5()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::segmented_track())
                    .flex()
                    .gap_0p5()
                    .child(option(
                        "theme-system",
                        t!("settings.appearance.system"),
                        theme::ThemePreference::System,
                    ))
                    .child(option(
                        "theme-light",
                        t!("settings.appearance.light"),
                        theme::ThemePreference::Light,
                    ))
                    .child(option(
                        "theme-dark",
                        t!("settings.appearance.dark"),
                        theme::ThemePreference::Dark,
                    )),
            )
    }

    /// Interface language: follow the OS (default) or force English/Spanish.
    fn language_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = notes_i18n::preference();
        let option = |id: &'static str, label: String, value: LanguagePreference| {
            let selected = current == value;
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded(px(theme::RADIUS_SM))
                .cursor_pointer()
                .text_size(px(theme::TEXT_UI_SMALL))
                .text_color(if selected {
                    theme::ink()
                } else {
                    theme::ink_muted()
                })
                .when(selected, |tab| {
                    tab.bg(theme::segmented_thumb())
                        .shadow(theme::shadow_chip())
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_language(value, window, cx);
                }))
                .child(label)
        };
        div()
            .w_full()
            .bg(theme::canvas())
            .border_1()
            .border_color(theme::border_subtle())
            .rounded(px(theme::RADIUS_LG))
            .shadow(theme::shadow_chip())
            .p_5()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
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
                            .child(t!("language.title")),
                    )
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI_SMALL))
                            .text_color(theme::ink_muted())
                            .child(t!("language.description")),
                    ),
            )
            .child(
                div()
                    .p_0p5()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::segmented_track())
                    .flex()
                    .gap_0p5()
                    .child(option(
                        "language-system",
                        t!("language.system"),
                        LanguagePreference::System,
                    ))
                    .child(option(
                        "language-en",
                        Language::En.native_name().to_owned(),
                        LanguagePreference::Fixed(Language::En),
                    ))
                    .child(option(
                        "language-es",
                        Language::Es.native_name().to_owned(),
                        LanguagePreference::Fixed(Language::Es),
                    )),
            )
    }

    pub(super) fn settings_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fast_mode_enabled = self.state.settings.fast_mode;
        let fast_mode_status = self.selected_fast_mode_status(cx);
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
            .gap_5()
            .child(
                div()
                    .w_full()
                    .pb_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .font_family(SharedString::from(theme::FONT_SERIF))
                            .text_size(px(26.))
                            .text_color(theme::ink())
                            .child(t!("settings.title")),
                    )
                    .child(
                        Button::new("settings-back")
                            .label(t!("settings.back"))
                            .custom(subtle)
                            .rounded(px(theme::RADIUS_MD))
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
                            ),
                    ),
            )
            .child(self.appearance_section(cx))
            .child(self.language_section(cx))
            // Section 1: AI Routing & Providers
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .bg(theme::canvas())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .rounded(px(theme::RADIUS_LG))
                    .shadow(theme::shadow_chip())
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme::ink())
                                    .child(t!("settings.routing.title")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(theme::ink_muted())
                                    .child(t!("settings.routing.description")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pb_3()
                            .border_b_1()
                            .border_color(theme::border_subtle())
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                Checkbox::new("ai-fast-mode")
                                    .label(t!("settings.fast_mode.label"))
                                    .checked(fast_mode_enabled)
                                    .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                        let mut config = this.state.settings.clone();
                                        config.fast_mode = *enabled;
                                        if report(
                                            &mut this.status,
                                            this.state.save_settings(config),
                                            if *enabled {
                                                t!("settings.fast_mode.enabled")
                                            } else {
                                                t!("settings.fast_mode.disabled")
                                            },
                                        )
                                        .is_some()
                                        {
                                            this.last_suggested = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(theme::ink_muted())
                                    .child(t!("settings.fast_mode.description")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme::ink_muted())
                                    .child(t!("settings.task.label")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .bg(theme::segmented_track())
                                    .rounded(px(theme::RADIUS_MD))
                                    .p(px(3.))
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_0p5()
                                    .children(TASKS.into_iter().enumerate().map(
                                        |(index, task)| {
                                            let active = form.task == task;
                                            div()
                                                .id(SharedString::from(format!("task-{index}")))
                                                .px_2p5()
                                                .py_1()
                                                .rounded(px(theme::RADIUS_SM))
                                                .text_size(px(12.5))
                                                .cursor_pointer()
                                                .when(active, |tab| {
                                                    tab.bg(theme::segmented_thumb())
                                                        .shadow(theme::shadow_chip())
                                                        .font_medium()
                                                        .text_color(theme::ink())
                                                })
                                                .when(!active, |tab| {
                                                    tab.text_color(theme::ink_muted())
                                                        .hover(|s| s.text_color(theme::ink()))
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.settings.task = task;
                                                        this.load_route(window, cx);
                                                        cx.notify();
                                                    },
                                                ))
                                                .child(task_label(task))
                                        },
                                    )),
                            ),
                    )
                    .child(labeled_select(
                        t!("settings.provider.label"),
                        &form.provider_select,
                    ))
                    .when(form.provider != Kind::Fallback, |section| {
                        section.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme::ink_secondary())
                                        .child(t!("settings.model.label")),
                                )
                                .child(Select::new(&form.model_select).small())
                                .when(form.custom_model, |field| {
                                    field.child(Input::new(&form.model).small())
                                })
                                .when_some(fast_mode_status, |field, text| {
                                    field.child(
                                        div().text_xs().text_color(theme::ink_muted()).child(text),
                                    )
                                }),
                        )
                    })
                    .when(
                        matches!(
                            form.provider,
                            Kind::Cli(DesktopCli::Agy | DesktopCli::Codex | DesktopCli::Grok)
                        ),
                        |section| {
                            section.child(labeled_select(
                                t!("settings.effort.label"),
                                &form.effort_select,
                            ))
                        },
                    )
                    .when(
                        matches!(form.provider, Kind::Cloud(_) | Kind::Ollama),
                        |section| {
                            section
                                .child(labeled_field(t!("settings.endpoint.label"), &form.endpoint))
                        },
                    )
                    .when(matches!(form.provider, Kind::Cloud(_)), |section| {
                        section.child(labeled_field(t!("settings.api_key_env.label"), &form.key))
                    })
                    .when(form.provider == Kind::Ollama, |section| {
                        section.child(
                            Checkbox::new("ollama-opt-in")
                                .label(t!("settings.ollama.enable"))
                                .checked(form.enabled)
                                .on_click(cx.listener(|this, enabled: &bool, window, cx| {
                                    this.settings.enabled = *enabled;
                                    this.autosave_route(window, cx);
                                })),
                        )
                    })
                    .when_some(form.route_hint, |section, hint| {
                        section.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme::danger())
                                .child(hint.label()),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::ink_subtle())
                            .child(t!("settings.routing.autosave_note")),
                    ),
            )
            // Section 2: Code Execution
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .bg(theme::canvas())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .rounded(px(theme::RADIUS_LG))
                    .shadow(theme::shadow_chip())
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(theme::ink())
                            .child(t!("settings.code.title")),
                    )
                    .child(
                        Checkbox::new("bash-opt-in")
                            .label(t!("settings.code.bash"))
                            .checked(self.state.allow_bash().unwrap_or(false))
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                report(
                                    &mut this.status,
                                    this.state.set_allow_bash(*enabled),
                                    t!("settings.code.saved"),
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_sm()
                            .text_color(theme::ink_muted())
                            .child(t!("settings.code.description")),
                    ),
            )
            // Section 3: Encrypted Local Sync
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .bg(theme::canvas())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .rounded(px(theme::RADIUS_LG))
                    .shadow(theme::shadow_chip())
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme::ink())
                                    .child(t!("settings.sync.title")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(theme::ink_muted())
                                    .child(t!("settings.sync.description")),
                            ),
                    )
                    .child(labeled_field(t!("settings.sync.key_label"), &form.sync_key))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("export-sync")
                                    .label(t!("settings.sync.export"))
                                    .custom(subtle)
                                    .rounded(px(theme::RADIUS_MD))
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.sync_bundle(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("import-sync")
                                    .label(t!("settings.sync.import"))
                                    .custom(subtle)
                                    .rounded(px(theme::RADIUS_MD))
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.sync_bundle(true, window, cx)
                                    })),
                            ),
                    ),
            )
    }
}

fn labeled_field(label: String, input: &InputEntity) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(theme::ink_secondary())
                .child(label),
        )
        .child(Input::new(input).small())
}

fn labeled_select<T>(label: String, select: &Entity<SelectState<T>>) -> gpui::Div
where
    T: gpui_component::select::SelectDelegate + 'static,
{
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(theme::ink_secondary())
                .child(label),
        )
        .child(Select::new(select).small())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_status_text_reports_model_tool_and_reasoning() {
        let mut config = AiRoutingConfig::default();
        assert_eq!(
            routing_status_text(&config),
            "— · Fallback · Reasoning Default"
        );

        config.default_provider = Some(ProviderConfig::DesktopCli {
            cli: DesktopCli::Codex,
            model: Some("gpt-6.2-sol".into()),
            extra_args: ReasoningEffort::High.to_extra_args(DesktopCli::Codex),
        });
        assert_eq!(
            routing_status_text(&config),
            "gpt-6.2-sol · Codex CLI · Reasoning High"
        );

        config.default_provider = Some(ProviderConfig::DesktopCli {
            cli: DesktopCli::Claude,
            model: None,
            extra_args: Vec::new(),
        });
        assert_eq!(
            routing_status_text(&config),
            "default · Claude CLI · Reasoning Default"
        );

        config.default_provider = Some(ProviderConfig::CloudByok {
            kind: CloudProviderKind::OpenAi,
            endpoint: "https://api.openai.com/v1".into(),
            model: "  gpt-6.2-sol  ".into(),
            api_key_env: "OPENAI_API_KEY".into(),
            inline_api_key: None,
        });
        assert_eq!(
            routing_status_text(&config),
            "gpt-6.2-sol · OpenAI · Reasoning Default"
        );
    }

    #[test]
    fn reasoning_effort_round_trips_for_codex_and_grok() {
        for effort in [
            ReasoningEffort::Default,
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ] {
            let codex_args = effort.to_extra_args(DesktopCli::Codex);
            assert_eq!(
                ReasoningEffort::from_extra_args(DesktopCli::Codex, &codex_args),
                effort
            );
            let grok_args = effort.to_extra_args(DesktopCli::Grok);
            assert_eq!(
                ReasoningEffort::from_extra_args(DesktopCli::Grok, &grok_args),
                effort
            );
        }
        assert_eq!(
            ReasoningEffort::Low.to_extra_args(DesktopCli::Codex),
            vec!["-c", "model_reasoning_effort=\"low\""]
        );
        assert_eq!(
            ReasoningEffort::High.to_extra_args(DesktopCli::Grok),
            vec!["--effort", "high"]
        );
        assert!(
            ReasoningEffort::Low
                .to_extra_args(DesktopCli::Claude)
                .is_empty()
        );
    }

    #[test]
    fn fast_mode_status_text_reports_state_and_model_compatibility() {
        assert_eq!(fast_mode_status_text(Kind::Fallback, "", "", true), None);
        assert_eq!(
            fast_mode_status_text(
                Kind::Cloud(CloudProviderKind::OpenAi),
                "https://api.openai.com/v1/chat/completions",
                "gpt-6.2-sol",
                false,
            )
            .as_deref(),
            Some("Fast mode is off in settings — uses standard speed.")
        );
        assert_eq!(
            fast_mode_status_text(
                Kind::Cloud(CloudProviderKind::OpenAi),
                "https://api.openai.com/v1/chat/completions",
                "gpt-6.2-sol",
                true,
            )
            .as_deref(),
            Some("Fast mode active: OpenAI priority tier.")
        );
        assert!(
            fast_mode_status_text(
                Kind::Cloud(CloudProviderKind::Anthropic),
                "https://api.anthropic.com/v1/messages",
                "claude-sonnet-5-5",
                true,
            )
            .unwrap()
            .starts_with("Fast mode not applied:")
        );
        assert_eq!(
            fast_mode_status_text(Kind::Ollama, "http://localhost:11434", "gpt-oss:20b", true)
                .as_deref(),
            Some("Fast mode active: Ollama low thinking.")
        );
        assert_eq!(
            fast_mode_status_text(Kind::Cli(DesktopCli::Codex), "", "default", true).as_deref(),
            Some("Fast mode active: Codex fast tier.")
        );
        assert!(
            fast_mode_status_text(Kind::Cli(DesktopCli::Grok), "", "grok-4.7", true)
                .unwrap()
                .starts_with("Fast mode not applied:")
        );
    }
}
