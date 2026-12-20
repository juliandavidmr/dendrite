//! Default AI provider: the sidebar model picker, first-run auto-configuration, and the
//! "connect a provider" guide offered when nothing usable is installed.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, ClipboardItem, Context, Corner, Div, FontWeight, MouseButton, SharedString, Window,
    anchored, deferred, div, point, prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};
use notes_context::{Exec, SystemExec};
use notes_domain::{CloudProviderKind, DesktopCli, ProviderConfig};
use notes_i18n::t;

use super::{
    Editor, icons, report,
    settings::{self, Detected, Kind, PROVIDERS, ReasoningEffort},
    theme,
};

/// Set once the user (or first-run auto-configuration) has chosen a default route, so a
/// later deliberate switch to "no provider" is never silently overridden.
const PROVIDER_CHOSEN_KEY: &str = "ai_provider_chosen";

/// Cheapest current model per provider, in auto-configuration preference order: a
/// signed-in CLI first (it bills the plan the user already pays for), then cloud API
/// keys, then a local Ollama. The picker tags these rows "cheapest".
const AUTO_PICKS: [(Kind, &str, ReasoningEffort); 9] = [
    (
        Kind::Cli(DesktopCli::Claude),
        "claude-haiku-5-5",
        ReasoningEffort::Default,
    ),
    (
        Kind::Cli(DesktopCli::Codex),
        "gpt-6-luna",
        ReasoningEffort::Low,
    ),
    (
        Kind::Cli(DesktopCli::Agy),
        "gemini-4-hydrogen-low",
        ReasoningEffort::Default,
    ),
    (Kind::Cli(DesktopCli::Grok), "default", ReasoningEffort::Low),
    (
        Kind::Cli(DesktopCli::OpenCode),
        "opencode/deepseek-v4.1-flash-free",
        ReasoningEffort::Default,
    ),
    (
        Kind::Cloud(CloudProviderKind::Anthropic),
        "claude-haiku-5-5",
        ReasoningEffort::Default,
    ),
    (
        Kind::Cloud(CloudProviderKind::OpenAi),
        "gpt-6-luna",
        ReasoningEffort::Default,
    ),
    (
        Kind::Cloud(CloudProviderKind::Gemini),
        "gemini-4-hydrogen",
        ReasoningEffort::Default,
    ),
    (Kind::Ollama, "qwen3:8b", ReasoningEffort::Default),
];

const OLLAMA_DOWNLOAD_URL: &str = "https://ollama.com/download";

fn cheapest_model(kind: Kind) -> Option<&'static str> {
    AUTO_PICKS
        .iter()
        .find(|(candidate, _, _)| *candidate == kind)
        .map(|(_, model, _)| *model)
}

fn is_available(kind: Kind, detected: &Detected) -> bool {
    match kind {
        Kind::Cli(cli) => detected.clis.contains(&cli),
        Kind::Cloud(cloud) => detected.cloud_keys.contains(&cloud),
        Kind::Ollama => detected.ollama,
        Kind::Fallback => false,
    }
}

/// The first available provider in preference order, routed to its cheapest model.
fn auto_pick(detected: &Detected) -> Option<(Kind, ProviderConfig)> {
    AUTO_PICKS
        .iter()
        .find(|(kind, _, _)| is_available(*kind, detected))
        .and_then(|(kind, model, effort)| {
            route_for(*kind, model, None, Some(*effort)).map(|route| (*kind, route))
        })
}

/// Builds the default route for `kind` + `model`. Settings the user already tuned for the
/// same provider (endpoint, key variable, reasoning flags) carry over; `effort`
/// overrides the reasoning flags for CLIs.
fn route_for(
    kind: Kind,
    model: &str,
    current: Option<&ProviderConfig>,
    effort: Option<ReasoningEffort>,
) -> Option<ProviderConfig> {
    let (endpoint, key) = settings::default_endpoint_and_key(kind);
    Some(match (kind, current) {
        (Kind::Fallback | Kind::Cloud(CloudProviderKind::OpenAiCompatible), _) => return None,
        (Kind::Cli(cli), current) => {
            let extra_args = match (effort, current) {
                (Some(effort), _) => effort.to_extra_args(cli),
                (
                    None,
                    Some(ProviderConfig::DesktopCli {
                        cli: same,
                        extra_args,
                        ..
                    }),
                ) if *same == cli => extra_args.clone(),
                _ => Vec::new(),
            };
            ProviderConfig::DesktopCli {
                cli,
                model: (model != "default").then(|| model.to_owned()),
                extra_args,
            }
        }
        (
            Kind::Cloud(cloud),
            Some(ProviderConfig::CloudByok {
                kind: same,
                endpoint,
                api_key_env,
                inline_api_key,
                ..
            }),
        ) if *same == cloud => ProviderConfig::CloudByok {
            kind: cloud,
            endpoint: endpoint.clone(),
            model: model.to_owned(),
            api_key_env: api_key_env.clone(),
            inline_api_key: inline_api_key.clone(),
        },
        (Kind::Cloud(cloud), _) => ProviderConfig::CloudByok {
            kind: cloud,
            endpoint: endpoint.to_owned(),
            model: model.to_owned(),
            api_key_env: key.to_owned(),
            inline_api_key: None,
        },
        (Kind::Ollama, Some(ProviderConfig::Ollama { endpoint, .. })) => ProviderConfig::Ollama {
            endpoint: endpoint.clone(),
            model: model.to_owned(),
            enabled: true,
        },
        (Kind::Ollama, _) => ProviderConfig::Ollama {
            endpoint: endpoint.to_owned(),
            model: model.to_owned(),
            enabled: true,
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Readiness {
    Ready,
    Checking,
    NotInstalled,
    NeedsKey,
    NeedsEndpoint,
}

/// Which path the guide is showing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GuidePath {
    /// A Claude or ChatGPT subscription, used through its CLI.
    Plan,
    /// Free and private, through Ollama.
    Local,
    /// A developer API key.
    ApiKey,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Guide {
    path: GuidePath,
    /// Claude or Codex, on the plan path.
    cli: DesktopCli,
}

#[derive(Default)]
pub(super) struct PickerState {
    pub open: bool,
    /// Provider whose models the right-hand pane lists.
    focus: Option<Kind>,
    /// When an outside click last closed the picker; swallows the same click's toggle.
    closed_at: Option<Instant>,
    pub guide: Option<Guide>,
    /// A "Check again" is in flight: report the outcome when detection lands.
    recheck: bool,
}

fn plan_commands(cli: DesktopCli) -> (&'static str, &'static str) {
    match cli {
        DesktopCli::Codex => ("npm install -g @openai/codex", "codex login"),
        _ => ("curl -fsSL https://claude.ai/install.sh | bash", "claude"),
    }
}

impl Editor {
    pub(super) fn provider_configured(&self) -> bool {
        self.state.settings.default_provider.is_some() || !self.state.settings.routes.is_empty()
    }

    pub(super) fn mark_provider_chosen(&mut self) {
        // Non-fatal: at worst auto-configuration runs again on the next launch.
        let _ = self.state.save_ui_setting(PROVIDER_CHOSEN_KEY, "true");
    }

    fn provider_chosen(&self) -> bool {
        self.state
            .ui_setting(PROVIDER_CHOSEN_KEY)
            .ok()
            .flatten()
            .is_some()
    }

    /// Detection finished and found nothing usable while no route exists: the sidebar
    /// offers the setup guide.
    pub(super) fn needs_provider_setup(&self) -> bool {
        !self.provider_configured()
            && self.installed_clis().is_some_and(<[DesktopCli]>::is_empty)
            && !self.settings.ollama_installed
            && self.settings.cloud_keys.is_empty()
    }

    fn readiness(&self, kind: Kind) -> Readiness {
        match kind {
            Kind::Fallback => Readiness::Ready,
            Kind::Cloud(CloudProviderKind::OpenAiCompatible) => Readiness::NeedsEndpoint,
            Kind::Cloud(cloud) if self.settings.cloud_keys.contains(&cloud) => Readiness::Ready,
            Kind::Cloud(_) => Readiness::NeedsKey,
            Kind::Cli(cli) => match self.installed_clis() {
                None => Readiness::Checking,
                Some(found) if found.contains(&cli) => Readiness::Ready,
                Some(_) => Readiness::NotInstalled,
            },
            Kind::Ollama => match self.installed_clis() {
                None => Readiness::Checking,
                Some(_) if self.settings.ollama_installed => Readiness::Ready,
                Some(_) => Readiness::NotInstalled,
            },
        }
    }

    /// Runs after every detection pass. With nothing configured (and no deliberate
    /// "no provider" choice on record) it routes to the cheapest model of the best
    /// available provider.
    pub(super) fn on_providers_detected(
        &mut self,
        detected: &Detected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let recheck = std::mem::take(&mut self.picker.recheck);
        if !self.provider_configured()
            && (recheck || !self.provider_chosen())
            && let Some((kind, route)) = auto_pick(detected)
        {
            let model = settings::provider_model(&route);
            if self.apply_default_route(route, window, cx) {
                self.status.set_info(t!(
                    "providers.ai_ready",
                    model = model,
                    provider = settings::provider_label(kind)
                ));
            }
        }
        if recheck {
            if self.provider_configured() {
                self.picker.guide = None;
            } else {
                self.status.set_info(t!("providers.nothing_found"));
            }
        }
        cx.notify();
    }

    fn apply_default_route(
        &mut self,
        route: ProviderConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut config = self.state.settings.clone();
        config.default_provider = Some(route);
        if config == self.state.settings {
            return true;
        }
        if report(&mut self.status, self.state.save_settings(config), "").is_none() {
            return false;
        }
        self.mark_provider_chosen();
        if self.show_settings {
            self.load_route(window, cx);
        }
        self.last_suggested = None;
        self.schedule_proactive_suggest(window, cx);
        true
    }

    fn choose_model(
        &mut self,
        kind: Kind,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.state.settings.default_provider.clone();
        if let Some(route) = route_for(kind, model, current.as_ref(), None)
            && self.apply_default_route(route, window, cx)
        {
            self.status.set_info(t!(
                "providers.default_model",
                model = model,
                provider = settings::provider_label(kind)
            ));
        }
        self.close_model_picker();
        cx.notify();
    }

    pub(super) fn toggle_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.open {
            self.close_model_picker();
        } else if self
            .picker
            .closed_at
            .is_none_or(|at| at.elapsed() > Duration::from_millis(250))
        {
            self.picker.open = true;
            self.picker.focus = self
                .state
                .settings
                .default_provider
                .as_ref()
                .map(settings::provider_kind);
            if self.installed_clis().is_none() {
                self.detect_installed_clis(false, window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn close_model_picker(&mut self) {
        if self.picker.open {
            self.picker.open = false;
            self.picker.closed_at = Some(Instant::now());
        }
    }

    pub(super) fn open_provider_guide(&mut self, path: GuidePath, cli: DesktopCli) {
        self.close_model_picker();
        self.picker.guide = Some(Guide { path, cli });
    }

    fn recheck_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.recheck = true;
        self.detect_installed_clis(true, window, cx);
        cx.notify();
    }

    /// Opens Terminal with a fixed install/sign-in command (macOS); elsewhere, or if that
    /// fails to start, the command is copied instead.
    fn run_in_terminal(&mut self, command: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
        if cfg!(target_os = "macos") {
            let exec: Arc<dyn Exec> = match self.context.exec.clone() {
                Some(exec) => exec,
                None => Arc::new(SystemExec::with_path("/usr/bin:/bin".into())),
            };
            if let Some(osascript) = exec.which("osascript") {
                // Commands are compile-time constants without quotes or backslashes.
                let script = format!(
                    "tell application \"Terminal\"\nactivate\ndo script \"{command}\"\nend tell"
                );
                cx.background_executor()
                    .spawn(async move {
                        let _ =
                            exec.run(&osascript, &["-e".into(), script], Duration::from_secs(10));
                    })
                    .detach();
                self.status.set_info(t!("providers.terminal_opened"));
                cx.notify();
                return;
            }
        }
        self.status
            .set_info(t!("providers.copied_command", command = command));
        cx.notify();
    }

    /// The provider + model popover, anchored above the sidebar's model row.
    pub(super) fn render_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.state.settings.default_provider.as_ref();
        let current_kind = current.map(settings::provider_kind);
        let current_model = current.map(settings::provider_model);

        let mut kinds: Vec<Kind> = PROVIDERS
            .iter()
            .map(|(kind, _)| *kind)
            .filter(|kind| *kind != Kind::Fallback)
            .collect();
        kinds.sort_by_key(|kind| self.readiness(*kind) != Readiness::Ready);
        let focus = self
            .picker
            .focus
            .or(current_kind)
            .or_else(|| kinds.first().copied())
            .unwrap_or(Kind::Cli(DesktopCli::Claude));

        let model_pane = self.render_picker_models(
            focus,
            (current_kind == Some(focus))
                .then(|| current_model.clone())
                .flatten(),
            cx,
        );

        let provider_rows: Vec<_> = kinds
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let readiness = self.readiness(kind);
                let focused = kind == focus;
                let hint = match readiness {
                    Readiness::Ready | Readiness::Checking => None,
                    Readiness::NotInstalled => Some(t!("providers.not_installed")),
                    Readiness::NeedsKey => Some(t!("providers.no_key")),
                    Readiness::NeedsEndpoint => Some(t!("providers.setup")),
                };
                div()
                    .id(("picker-provider", index))
                    .h(px(30.))
                    .px_2()
                    .rounded(px(theme::RADIUS_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(theme::TEXT_UI_SMALL))
                    .text_color(if readiness == Readiness::Ready {
                        theme::ink()
                    } else {
                        theme::ink_muted()
                    })
                    .when(focused, |row| row.bg(theme::sidebar_active()))
                    .when(!focused, |row| {
                        row.hover(|row| row.bg(theme::sidebar_hover()))
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.picker.focus != Some(kind) {
                            this.picker.focus = Some(kind);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picker.focus = Some(kind);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(settings::provider_label(kind)),
                    )
                    .when_some(hint, |row, hint| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(theme::TEXT_UI_TINY))
                                .text_color(theme::ink_subtle())
                                .child(hint),
                        )
                    })
                    .when(current_kind == Some(kind), |row| {
                        row.child(icons::icon_sized(icons::CHECK, 13.0, theme::claude_warm()))
                    })
            })
            .collect();

        let panel = div()
            .id("model-picker")
            .occlude()
            .w(px(468.))
            .h(px(340.))
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .shadow(theme::shadow_popover())
            .overflow_hidden()
            .text_color(theme::ink())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_model_picker();
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("picker-providers")
                            .w(px(176.))
                            .flex_none()
                            .p_1()
                            .border_r_1()
                            .border_color(theme::border_subtle())
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(provider_rows),
                    )
                    .child(model_pane),
            )
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(theme::border_subtle())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(theme::TEXT_UI_TINY))
                            .text_color(theme::ink_muted())
                            .child(t!("providers.reasoning_hint")),
                    )
                    .child(
                        Button::new("picker-open-settings")
                            .label(t!("providers.settings"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_model_picker();
                                if !this.show_settings {
                                    this.toggle_settings(window, cx);
                                }
                                cx.notify();
                            })),
                    ),
            );

        deferred(
            anchored()
                .anchor(Corner::BottomLeft)
                .offset(point(px(0.), px(-6.)))
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn render_picker_models(
        &self,
        kind: Kind,
        current_model: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = settings::provider_label(kind);
        let pane = div().flex_1().min_w_0().flex().flex_col().child(
            div()
                .flex_none()
                .px_3()
                .pt_2p5()
                .pb_1()
                .text_size(px(theme::TEXT_UI_SMALL))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.clone()),
        );
        let readiness = self.readiness(kind);
        if readiness != Readiness::Ready {
            let (message, action): (SharedString, Option<(String, GuidePath, DesktopCli)>) =
                match (readiness, kind) {
                    (Readiness::Checking, _) => (t!("providers.looking_for_tools").into(), None),
                    (
                        Readiness::NotInstalled,
                        Kind::Cli(cli @ (DesktopCli::Claude | DesktopCli::Codex)),
                    ) => (
                        t!("providers.cli_not_installed", name = label).into(),
                        Some((t!("providers.show_me_how"), GuidePath::Plan, cli)),
                    ),
                    (Readiness::NotInstalled, Kind::Cli(cli)) => (
                        t!(
                            "providers.install_then_check",
                            binary = settings::cli_binary(cli)
                        )
                        .into(),
                        None,
                    ),
                    (Readiness::NotInstalled, _) => (
                        t!("providers.ollama_private").into(),
                        Some((
                            t!("providers.show_me_how"),
                            GuidePath::Local,
                            DesktopCli::Claude,
                        )),
                    ),
                    (Readiness::NeedsKey, kind) => (
                        t!(
                            "providers.set_key_env",
                            variable = settings::default_endpoint_and_key(kind).1
                        )
                        .into(),
                        Some((
                            t!("providers.show_me_how"),
                            GuidePath::ApiKey,
                            DesktopCli::Claude,
                        )),
                    ),
                    _ => (t!("providers.needs_endpoint").into(), None),
                };
            let needs_settings = readiness == Readiness::NeedsEndpoint;
            let can_recheck = matches!(readiness, Readiness::NotInstalled) && action.is_none();
            return pane
                .child(
                    div()
                        .px_3()
                        .pt_1()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2p5()
                        .child(
                            div()
                                .text_size(px(theme::TEXT_UI_SMALL))
                                .text_color(theme::ink_muted())
                                .child(message),
                        )
                        .when_some(action, |col, (text, path, cli)| {
                            col.child(
                                Button::new("picker-setup")
                                    .label(text)
                                    .primary()
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_provider_guide(path, cli);
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(needs_settings, |col| {
                            col.child(
                                Button::new("picker-endpoint-settings")
                                    .label(t!("providers.open_settings"))
                                    .primary()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_model_picker();
                                        if !this.show_settings {
                                            this.toggle_settings(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(can_recheck, |col| {
                            col.child(
                                Button::new("picker-recheck")
                                    .label(t!("providers.check_again"))
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.recheck_providers(window, cx);
                                    })),
                            )
                        }),
                )
                .into_any_element();
        }

        let cheapest = cheapest_model(kind);
        let rows: Vec<_> = settings::preset_models(kind)
            .iter()
            .enumerate()
            .map(|(index, model)| {
                let model: &'static str = model;
                let selected = current_model.as_deref() == Some(model);
                div()
                    .id(("picker-model", index))
                    .h(px(30.))
                    .px_2()
                    .rounded(px(theme::RADIUS_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(theme::TEXT_UI_SMALL))
                    .hover(|row| row.bg(theme::sidebar_hover()))
                    .active(|row| row.bg(theme::sidebar_active()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_model(kind, model, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(selected, |text| text.font_weight(FontWeight::MEDIUM))
                            .child(if model == "default" {
                                t!("providers.cli_default")
                            } else {
                                model.to_owned()
                            }),
                    )
                    .when(cheapest == Some(model), |row| {
                        row.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .rounded(px(theme::RADIUS_PILL))
                                .bg(theme::tint_warm())
                                .border_1()
                                .border_color(theme::tint_warm_border())
                                .text_size(px(theme::TEXT_UI_TINY))
                                .text_color(theme::claude_warm())
                                .child(t!("providers.cheapest")),
                        )
                    })
                    .child(div().flex_none().w(px(13.)).when(selected, |slot| {
                        slot.child(icons::icon_sized(icons::CHECK, 13.0, theme::claude_warm()))
                    }))
            })
            .collect();
        pane.child(
            div()
                .id("picker-models")
                .flex_1()
                .min_h_0()
                .px_1()
                .pb_1()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(rows),
        )
        .into_any_element()
    }

    /// Small sidebar card shown when nothing usable was found on this computer.
    pub(super) fn render_ai_nudge(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("ai-setup-nudge")
            .mb_1()
            .px_2p5()
            .py_2()
            .rounded(px(theme::RADIUS_MD))
            .bg(theme::tint_warm())
            .border_1()
            .border_color(theme::tint_warm_border())
            .cursor_pointer()
            .hover(|card| card.border_color(theme::claude_warm()))
            .flex()
            .items_start()
            .gap_2()
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_provider_guide(GuidePath::Plan, DesktopCli::Claude);
                cx.notify();
            }))
            .child(div().pt(px(1.)).child(icons::icon_sized(
                icons::SPARKLES,
                13.5,
                theme::claude_warm(),
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI_SMALL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink())
                            .child(t!("providers.connect_provider")),
                    )
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI_TINY))
                            .text_color(theme::ink_muted())
                            .child(t!("providers.nudge_detail")),
                    ),
            )
    }

    /// The setup guide: one path per kind of person, each a few numbered steps.
    pub(super) fn render_provider_guide(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let guide = self.picker.guide?;
        let checking = self.picker.recheck;
        let steps = match guide.path {
            GuidePath::Plan => self.plan_steps(guide.cli, cx),
            GuidePath::Local => self.local_steps(cx),
            GuidePath::ApiKey => self.api_key_steps(cx),
        };
        let tab = |id: &'static str, label: String, path: GuidePath| {
            let selected = guide.path == path;
            div()
                .id(id)
                .flex_1()
                .px_3()
                .py_1()
                .rounded(px(theme::RADIUS_SM))
                .cursor_pointer()
                .text_center()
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
                .when(!selected, |tab| {
                    tab.hover(|tab| tab.text_color(theme::ink()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(guide) = this.picker.guide.as_mut() {
                        guide.path = path;
                    }
                    cx.notify();
                }))
                .child(label)
        };
        let computer = if cfg!(target_os = "macos") {
            t!("providers.tab_local_mac")
        } else {
            t!("providers.tab_local_pc")
        };

        let close = cx.listener(|this, _, _, cx| {
            this.picker.guide = None;
            cx.notify();
        });
        Some(
            div()
                .id("provider-guide-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.18))
                .flex()
                .justify_center()
                .on_mouse_down(MouseButton::Left, close)
                .child(
                    div()
                        .id("provider-guide")
                        .occlude()
                        .mt(px(88.))
                        .w(px(540.))
                        .max_h(px(600.))
                        .flex()
                        .flex_col()
                        .rounded(px(theme::RADIUS_LG))
                        .bg(theme::surface_elevated())
                        .border_1()
                        .border_color(theme::border_card())
                        .shadow(theme::shadow_popover())
                        .overflow_hidden()
                        .text_color(theme::ink())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px_5()
                                .pt_5()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap_3()
                                        .child(
                                            div()
                                                .font_family(SharedString::from(theme::FONT_SERIF))
                                                .text_size(px(22.))
                                                .child(t!("providers.connect_provider")),
                                        )
                                        .child(
                                            Button::new("provider-guide-close")
                                                .label(t!("providers.not_now"))
                                                .ghost()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.picker.guide = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::TEXT_UI_SMALL))
                                        .text_color(theme::ink_muted())
                                        .child(t!("providers.guide_intro")),
                                ),
                        )
                        .child(
                            div().px_5().pt_4().child(
                                div()
                                    .p_0p5()
                                    .rounded(px(theme::RADIUS_MD))
                                    .bg(theme::segmented_track())
                                    .flex()
                                    .gap_0p5()
                                    .child(tab(
                                        "guide-plan",
                                        t!("providers.tab_plan"),
                                        GuidePath::Plan,
                                    ))
                                    .child(tab("guide-local", computer, GuidePath::Local))
                                    .child(tab(
                                        "guide-key",
                                        t!("providers.tab_api_key"),
                                        GuidePath::ApiKey,
                                    )),
                            ),
                        )
                        .child(
                            div()
                                .id("provider-guide-steps")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .px_5()
                                .py_4()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .children(steps),
                        )
                        .child(
                            div()
                                .px_5()
                                .py_3()
                                .border_t_1()
                                .border_color(theme::border_subtle())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(theme::TEXT_UI_TINY))
                                        .text_color(theme::ink_muted())
                                        .child(t!("providers.guide_footer")),
                                )
                                .child(
                                    Button::new("provider-guide-check")
                                        .label(if checking {
                                            t!("providers.checking")
                                        } else {
                                            t!("providers.check_again")
                                        })
                                        .primary()
                                        .small()
                                        .disabled(checking)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.recheck_providers(window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn plan_steps(&self, cli: DesktopCli, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (install, login) = plan_commands(cli);
        let installed = self
            .installed_clis()
            .is_some_and(|found| found.contains(&cli));
        let product = |id: &'static str, label: &'static str, value: DesktopCli| {
            let selected = cli == value;
            div()
                .id(id)
                .px_2p5()
                .py_0p5()
                .rounded(px(theme::RADIUS_PILL))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::TEXT_UI_SMALL))
                .when(selected, |chip| {
                    chip.bg(theme::tint_warm())
                        .border_color(theme::tint_warm_border())
                        .text_color(theme::claude_warm())
                })
                .when(!selected, |chip| {
                    chip.border_color(theme::border_subtle())
                        .text_color(theme::ink_muted())
                        .hover(|chip| chip.text_color(theme::ink()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(guide) = this.picker.guide.as_mut() {
                        guide.cli = value;
                    }
                    cx.notify();
                }))
                .child(label)
        };
        vec![
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(theme::TEXT_UI_SMALL))
                .text_color(theme::ink_muted())
                .child(t!("providers.i_pay_for"))
                .child(product("guide-claude", "Claude", DesktopCli::Claude))
                .child(product("guide-codex", "ChatGPT", DesktopCli::Codex))
                .into_any_element(),
            guide_step(
                1,
                t!("providers.install_helper"),
                if cli == DesktopCli::Codex {
                    t!("providers.install_codex_detail")
                } else {
                    t!("providers.install_detail")
                },
            )
            .child(command_box("guide-install-copy", install, cx))
            .child(if installed {
                done_label(t!("providers.installed"))
            } else {
                Button::new("guide-install")
                    .label(t!("providers.install_in_terminal"))
                    .primary()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| this.run_in_terminal(install, cx)))
                    .into_any_element()
            })
            .into_any_element(),
            guide_step(
                2,
                t!("providers.sign_in_plan"),
                t!("providers.login_detail"),
            )
            .child(command_box("guide-login-copy", login, cx))
            .child(
                Button::new("guide-login")
                    .label(t!("providers.sign_in"))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| this.run_in_terminal(login, cx))),
            )
            .into_any_element(),
        ]
    }

    fn local_steps(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        const PULL: &str = "ollama pull qwen3:8b";
        vec![
            guide_step(
                1,
                t!("providers.download_ollama"),
                t!("providers.ollama_download_detail"),
            )
            .child(if self.settings.ollama_installed {
                done_label(t!("providers.installed"))
            } else {
                Button::new("guide-ollama-download")
                    .label(t!("providers.open_download_page"))
                    .primary()
                    .xsmall()
                    .on_click(|_, _, cx| cx.open_url(OLLAMA_DOWNLOAD_URL))
                    .into_any_element()
            })
            .into_any_element(),
            guide_step(2, t!("providers.get_model"), t!("providers.model_size"))
                .child(command_box("guide-pull-copy", PULL, cx))
                .child(
                    Button::new("guide-pull")
                        .label(t!("providers.run_in_terminal"))
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| this.run_in_terminal(PULL, cx))),
                )
                .into_any_element(),
        ]
    }

    fn api_key_steps(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        const SETENV: &str = "launchctl setenv ANTHROPIC_API_KEY your-key";
        vec![
            guide_step(
                1,
                t!("providers.expose_key"),
                t!("providers.expose_key_detail"),
            )
            .child(command_box("guide-key-copy", SETENV, cx))
            .into_any_element(),
            guide_step(
                2,
                t!("providers.restart_dendrite"),
                t!("providers.restart_detail"),
            )
            .child(
                Button::new("guide-key-settings")
                    .label(t!("providers.open_settings"))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.picker.guide = None;
                        if !this.show_settings {
                            this.toggle_settings(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element(),
        ]
    }
}

/// A numbered step: badge, title, one line of detail; callers append its actions.
fn guide_step(number: usize, title: String, detail: String) -> Div {
    div().flex().flex_col().items_start().gap_2().child(
        div()
            .flex()
            .items_start()
            .gap_2p5()
            .child(
                div()
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(theme::RADIUS_PILL))
                    .bg(theme::tint_warm())
                    .border_1()
                    .border_color(theme::tint_warm_border())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(theme::TEXT_UI_TINY))
                    .text_color(theme::claude_warm())
                    .child(number.to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(theme::TEXT_UI_SMALL))
                            .text_color(theme::ink_muted())
                            .child(detail),
                    ),
            ),
    )
}

/// A command in a monospace well with a copy control, indented under its step title.
fn command_box(
    id: &'static str,
    command: &'static str,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    div()
        .ml(px(30.))
        .w(px(440.))
        .max_w_full()
        .px_2p5()
        .py_1p5()
        .rounded(px(theme::RADIUS_SM))
        .bg(theme::surface_subtle())
        .border_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(SharedString::from(theme::FONT_MONO))
                .text_size(px(theme::TEXT_UI_SMALL))
                .child(command),
        )
        .child(
            div()
                .id(id)
                .flex_none()
                .p_1()
                .rounded(px(theme::RADIUS_SM))
                .cursor_pointer()
                .hover(|copy| copy.bg(theme::sidebar_hover()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                    this.status.set_info(t!("providers.copied"));
                    cx.notify();
                }))
                .child(icons::icon_sized(icons::COPY, 12.5, theme::ink_muted())),
        )
}

fn done_label(text: String) -> AnyElement {
    div()
        .ml(px(30.))
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(theme::TEXT_UI_SMALL))
        .text_color(theme::claude_warm())
        .child(icons::icon_sized(icons::CHECK, 13.0, theme::claude_warm()))
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(clis: &[DesktopCli], cloud: &[CloudProviderKind], ollama: bool) -> Detected {
        Detected {
            clis: clis.to_vec(),
            ollama,
            cloud_keys: cloud.to_vec(),
        }
    }

    #[test]
    fn auto_pick_prefers_cli_plans_and_their_cheapest_model() {
        let (kind, route) = auto_pick(&detected(
            &[DesktopCli::Codex, DesktopCli::Claude],
            &[CloudProviderKind::OpenAi],
            true,
        ))
        .unwrap();
        assert_eq!(kind, Kind::Cli(DesktopCli::Claude));
        assert_eq!(
            route,
            ProviderConfig::DesktopCli {
                cli: DesktopCli::Claude,
                model: Some("claude-haiku-5-5".into()),
                extra_args: vec![],
            }
        );

        let (_, codex) = auto_pick(&detected(&[DesktopCli::Codex], &[], false)).unwrap();
        assert_eq!(
            codex,
            ProviderConfig::DesktopCli {
                cli: DesktopCli::Codex,
                model: Some("gpt-6-luna".into()),
                extra_args: vec!["-c".into(), "model_reasoning_effort=\"low\"".into()],
            }
        );
    }

    #[test]
    fn auto_pick_falls_back_to_cloud_keys_then_ollama_then_nothing() {
        let (_, cloud) = auto_pick(&detected(&[], &[CloudProviderKind::Gemini], true)).unwrap();
        assert!(matches!(
            cloud,
            ProviderConfig::CloudByok { kind: CloudProviderKind::Gemini, ref api_key_env, .. }
                if api_key_env == "GEMINI_API_KEY"
        ));
        let (kind, ollama) = auto_pick(&detected(&[], &[], true)).unwrap();
        assert_eq!(kind, Kind::Ollama);
        assert!(matches!(
            ollama,
            ProviderConfig::Ollama { enabled: true, .. }
        ));
        assert!(auto_pick(&Detected::default()).is_none());
    }

    #[test]
    fn choosing_a_model_keeps_settings_tuned_for_the_same_provider() {
        let current = ProviderConfig::DesktopCli {
            cli: DesktopCli::Codex,
            model: Some("gpt-6-sol".into()),
            extra_args: vec!["-c".into(), "model_reasoning_effort=\"high\"".into()],
        };
        let route = route_for(
            Kind::Cli(DesktopCli::Codex),
            "gpt-6-luna",
            Some(&current),
            None,
        )
        .unwrap();
        assert_eq!(
            route,
            ProviderConfig::DesktopCli {
                cli: DesktopCli::Codex,
                model: Some("gpt-6-luna".into()),
                extra_args: vec!["-c".into(), "model_reasoning_effort=\"high\"".into()],
            }
        );
        let other = route_for(
            Kind::Cli(DesktopCli::Claude),
            "default",
            Some(&current),
            None,
        );
        assert_eq!(
            other,
            Some(ProviderConfig::DesktopCli {
                cli: DesktopCli::Claude,
                model: None,
                extra_args: vec![],
            })
        );
        assert!(
            route_for(
                Kind::Cloud(CloudProviderKind::OpenAiCompatible),
                "x",
                None,
                None
            )
            .is_none()
        );
    }

    #[test]
    fn every_auto_pick_is_a_listed_preset() {
        for (kind, model, _) in AUTO_PICKS {
            assert!(
                settings::preset_models(kind).contains(&model),
                "{model} missing from {kind:?} presets"
            );
        }
    }
}
