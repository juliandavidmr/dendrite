// Hallmark · redesign: full · scope: app · genre: modern-minimal · theme: claude-reference (by request) · v2.0.0
// Hallmark · pre-emit critique: P5 H5 E5 S5 R5 V5 · cut: removed garden chrome, navbar link button, navbar trash button, and two-line note cards in favor of single-line translucent sidebar, inline @ autocomplete, contextual menus, and elevated Claude composer

use gpui::{App, BoxShadow, Hsla, Rgba, point, px, rgb};
use gpui_component::{ThemeMode, button::ButtonCustomVariant, theme::Theme};

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use gpui::{Window, WindowAppearance};

// Claude Code / Claude Desktop reference palette tokens (light) with Notion-like dark values.
pub const CANVAS_HEX: u32 = 0xFFFFFF;
pub const INK_HEX: u32 = 0x1A1A18;
pub const CLAUDE_WARM_HEX: u32 = 0xC6613F;
pub const DANGER_HEX: u32 = 0xB9382C;
pub const LINK_BLUE_HEX: u32 = 0x2C59B5;

const CHART_PALETTE: [u32; 5] = [INK_HEX, CLAUDE_WARM_HEX, 0x5B6B7C, 0x8A7A63, 0x3D6B59];
const CHART_PALETTE_DARK: [u32; 5] = [0xD4D4D1, 0xE0825F, 0x8FA2B6, 0xB9A684, 0x6FAE92];

// Layout, geometry & typography tokens
pub const WINDOW_WIDTH: f32 = 1280.0;
pub const WINDOW_HEIGHT: f32 = 820.0;
pub const SIDEBAR_WIDTH: f32 = 256.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 180.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 420.0;
pub const DRAWER_WIDTH: f32 = 380.0;
pub const TOP_BAR_HEIGHT: f32 = 48.0;
pub const SETTINGS_MAX_WIDTH: f32 = 680.0;
pub const MACOS_TRAFFIC_LIGHT_PAD: f32 = 76.0;
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 16.0;
pub const RADIUS_PILL: f32 = 999.0;

/// Body text: 16px with a 1.5 line height (Notion and Obsidian defaults).
pub const TEXT_BODY: f32 = 16.0;
pub const LINE_HEIGHT_BODY: f32 = 24.0;
pub const TEXT_H1: f32 = 30.0;
pub const TEXT_H2: f32 = 24.0;
pub const TEXT_H3: f32 = 20.0;
pub const TEXT_CODE: f32 = 14.0;
/// UI chrome sizes.
pub const TEXT_UI: f32 = 14.0;
pub const TEXT_UI_SMALL: f32 = 12.5;
pub const TEXT_UI_TINY: f32 = 11.0;

#[cfg(target_os = "macos")]
pub const FONT_SANS: &str = ".SystemUIFont";
#[cfg(target_os = "windows")]
pub const FONT_SANS: &str = "Segoe UI";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const FONT_SANS: &str = "Inter";
pub const FONT_SERIF: &str = "Charter";
#[cfg(target_os = "macos")]
pub const FONT_MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const FONT_MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const FONT_MONO: &str = "DejaVu Sans Mono";

/// The user's theme choice; `System` follows the OS appearance like Obsidian and Notion.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn resolve(self, appearance: WindowAppearance) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        }
    }
}

static PREFERENCE: AtomicU8 = AtomicU8::new(0);
static DARK: AtomicBool = AtomicBool::new(false);

pub fn preference() -> ThemePreference {
    match PREFERENCE.load(Ordering::Relaxed) {
        1 => ThemePreference::Light,
        2 => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

pub fn set_preference(preference: ThemePreference) {
    let value = match preference {
        ThemePreference::System => 0,
        ThemePreference::Light => 1,
        ThemePreference::Dark => 2,
    };
    PREFERENCE.store(value, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Resolves the preference against the window's appearance and re-installs colors.
pub fn apply(window: &Window, cx: &mut App) {
    DARK.store(preference().resolve(window.appearance()), Ordering::Relaxed);
    install(cx);
}

fn pick(light: u32, dark: u32) -> Hsla {
    rgb(if is_dark() { dark } else { light }).into()
}

fn pick_rgba(light: (u8, u8, u8, f32), dark: (u8, u8, u8, f32)) -> Hsla {
    let (r, g, b, a) = if is_dark() { dark } else { light };
    rgba_hsla_parts(r, g, b, a).into()
}

const fn rgba_hsla_parts(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

pub fn canvas() -> Hsla {
    pick(CANVAS_HEX, 0x191919)
}

pub fn sidebar_bg() -> Hsla {
    pick_rgba((243, 242, 240, 0.80), (32, 32, 31, 0.86))
}

pub fn sidebar_bg_solid() -> Hsla {
    pick(0xF5F4F2, 0x202020)
}

pub fn sidebar_hover() -> Hsla {
    pick_rgba((26, 26, 24, 0.055), (255, 255, 255, 0.055))
}

pub fn sidebar_active() -> Hsla {
    pick_rgba((26, 26, 24, 0.095), (255, 255, 255, 0.095))
}

pub fn surface_subtle() -> Hsla {
    pick(0xF8F8F7, 0x202020)
}

pub fn surface_elevated() -> Hsla {
    pick(0xFFFFFF, 0x252525)
}

pub fn segmented_track() -> Hsla {
    pick(0xEDEDEB, 0x2C2C2B)
}

pub fn segmented_thumb() -> Hsla {
    pick(0xFFFFFF, 0x3A3A38)
}

pub fn border_sidebar() -> Hsla {
    pick_rgba((26, 26, 24, 0.10), (255, 255, 255, 0.08))
}

pub fn border_subtle() -> Hsla {
    pick(0xEAEAE8, 0x2F2F2E)
}

pub fn border_card() -> Hsla {
    pick(0xDFDFDC, 0x373736)
}

pub fn border_strong() -> Hsla {
    pick(0xC8C8C4, 0x4A4A48)
}

pub fn ink() -> Hsla {
    pick(INK_HEX, 0xD4D4D1)
}

pub fn ink_secondary() -> Hsla {
    pick(0x3F3F3C, 0xB8B8B4)
}

pub fn ink_muted() -> Hsla {
    pick(0x70706B, 0x9B9B97)
}

pub fn ink_subtle() -> Hsla {
    pick(0x8E8E89, 0x7D7D79)
}

pub fn accent() -> Hsla {
    pick(0x1A1A18, 0xE6E6E3)
}

pub fn accent_hover() -> Hsla {
    pick(0x333330, 0xFFFFFF)
}

pub fn accent_ink() -> Hsla {
    pick(0xFFFFFF, 0x191919)
}

pub fn claude_warm() -> Hsla {
    pick(CLAUDE_WARM_HEX, 0xE0825F)
}

/// Distinct, quiet tones that tell overlapping Live lens origins apart in the editor.
const LENS_TONES: [((u8, u8, u8), (u8, u8, u8)); 5] = [
    ((198, 97, 63), (224, 130, 95)),
    ((59, 118, 214), (110, 168, 254)),
    ((46, 140, 92), (123, 201, 154)),
    ((137, 90, 204), (180, 146, 240)),
    ((176, 130, 24), (226, 186, 92)),
];

pub const LENS_TONE_COUNT: usize = LENS_TONES.len();

/// The rail and dot color of a lens; `tone` wraps around the palette.
pub fn lens_tone(tone: usize) -> Hsla {
    let (light, dark) = LENS_TONES[tone % LENS_TONES.len()];
    pick_rgba(
        (light.0, light.1, light.2, 1.0),
        (dark.0, dark.1, dark.2, 1.0),
    )
}

/// The faint background laid over a lens's origin blocks while it is highlighted.
pub fn lens_tint(tone: usize) -> Hsla {
    let (light, dark) = LENS_TONES[tone % LENS_TONES.len()];
    pick_rgba(
        (light.0, light.1, light.2, 0.08),
        (dark.0, dark.1, dark.2, 0.10),
    )
}

pub fn tint_warm() -> Hsla {
    pick_rgba((198, 97, 63, 0.10), (224, 130, 95, 0.22))
}

pub fn tint_warm_border() -> Hsla {
    pick_rgba((198, 97, 63, 0.28), (224, 130, 95, 0.36))
}

pub fn drop_target_bg() -> Hsla {
    pick_rgba((198, 97, 63, 0.10), (224, 130, 95, 0.16))
}

pub fn drop_target_border() -> Hsla {
    claude_warm()
}

pub fn block_text_color(color: notes_domain::TextColor) -> Hsla {
    use notes_domain::TextColor;
    match color {
        TextColor::Default => ink(),
        TextColor::Gray => pick(0x70706B, 0x9B9B97),
        TextColor::Red => pick(0xB9382C, 0xE57368),
        TextColor::Orange => pick(0xC6613F, 0xE0825F),
        TextColor::Amber => pick(0xA16207, 0xD9A441),
        TextColor::Green => pick(0x2F6B4F, 0x5FB088),
        TextColor::Blue => pick(0x2C59B5, 0x6C9BEF),
        TextColor::Purple => pick(0x6D45A5, 0xA888DB),
    }
}

pub fn block_highlight_bg(color: notes_domain::TextColor) -> Hsla {
    use notes_domain::TextColor;
    let alpha = if is_dark() { 0.28 } else { 0.13 };
    let (r, g, b) = match color {
        TextColor::Default => return rgba_hsla_parts(0, 0, 0, 0.0).into(),
        TextColor::Gray => (112, 112, 107),
        TextColor::Red => (185, 56, 44),
        TextColor::Orange => (198, 97, 63),
        // Amber doubles as the `==highlight==` color, so it is a little stronger.
        TextColor::Amber => return rgba_hsla_parts(230, 180, 40, alpha + 0.12).into(),
        TextColor::Green => (47, 107, 79),
        TextColor::Blue => (44, 89, 181),
        TextColor::Purple => (109, 69, 165),
    };
    rgba_hsla_parts(r, g, b, alpha).into()
}

pub fn block_selection_bg() -> Hsla {
    pick_rgba((35, 131, 226, 0.14), (35, 131, 226, 0.28))
}

pub fn danger() -> Hsla {
    pick(DANGER_HEX, 0xE57368)
}

pub fn tint_danger() -> Hsla {
    pick_rgba((185, 56, 44, 0.09), (229, 115, 104, 0.16))
}

pub fn link_blue() -> Hsla {
    pick(LINK_BLUE_HEX, 0x6C9BEF)
}

pub fn chart_color(index: usize) -> Hsla {
    let palette = if is_dark() {
        CHART_PALETTE_DARK
    } else {
        CHART_PALETTE
    };
    rgb(palette[index % palette.len()]).into()
}

pub fn shadow_card() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba_hsla_parts(0, 0, 0, 0.05).into(),
            offset: point(px(0.), px(2.)),
            blur_radius: px(8.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: rgba_hsla_parts(0, 0, 0, 0.04).into(),
            offset: point(px(0.), px(6.)),
            blur_radius: px(20.),
            spread_radius: px(-2.),
        },
    ]
}

pub fn shadow_popover() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba_hsla_parts(0, 0, 0, 0.08).into(),
            offset: point(px(0.), px(4.)),
            blur_radius: px(16.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: rgba_hsla_parts(0, 0, 0, 0.06).into(),
            offset: point(px(0.), px(10.)),
            blur_radius: px(32.),
            spread_radius: px(-4.),
        },
    ]
}

pub fn shadow_chip() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: rgba_hsla_parts(0, 0, 0, 0.05).into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
    }]
}

pub fn chip_button(selected: bool, cx: &App) -> ButtonCustomVariant {
    if selected {
        ButtonCustomVariant::new(cx)
            .color(sidebar_active())
            .foreground(ink())
            .border(border_strong())
            .hover(sidebar_hover())
            .active(sidebar_active())
    } else {
        ButtonCustomVariant::new(cx)
            .color(surface_subtle())
            .foreground(ink_secondary())
            .border(border_subtle())
            .hover(sidebar_hover())
            .active(sidebar_active())
    }
}

pub fn subtle_button(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(surface_elevated())
        .foreground(ink())
        .border(border_card())
        .hover(surface_subtle())
        .active(segmented_track())
}

pub fn primary_icon_button(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(accent())
        .foreground(accent_ink())
        .border(accent())
        .hover(accent_hover())
        .active(accent_hover())
}

/// Apply the Claude Code reference palette to `gpui_component`'s global theme at app startup.
pub fn install(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.mode = if is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    theme.font_family = FONT_SANS.into();
    theme.mono_font_family = FONT_MONO.into();
    theme.font_size = px(TEXT_UI);
    theme.radius = px(RADIUS_MD);
    theme.radius_lg = px(RADIUS_LG);
    theme.shadow = true;

    let colors = &mut theme.colors;
    colors.background = canvas();
    colors.foreground = ink();
    colors.border = border_subtle();
    colors.input = border_card();
    colors.ring = border_strong();
    colors.caret = ink();
    colors.selection = tint_warm();

    colors.primary = accent();
    colors.primary_hover = accent_hover();
    colors.primary_active = accent_hover();
    colors.primary_foreground = accent_ink();

    colors.secondary = surface_subtle();
    colors.secondary_hover = segmented_track();
    colors.secondary_active = border_subtle();
    colors.secondary_foreground = ink();

    colors.accent = sidebar_hover();
    colors.accent_foreground = ink();

    colors.muted = surface_subtle();
    colors.muted_foreground = ink_muted();

    colors.popover = surface_elevated();
    colors.popover_foreground = ink();

    colors.sidebar = sidebar_bg();
    colors.sidebar_foreground = ink();
    colors.sidebar_border = border_sidebar();
    colors.sidebar_accent = sidebar_hover();
    colors.sidebar_accent_foreground = ink();
    colors.sidebar_primary = accent();
    colors.sidebar_primary_foreground = accent_ink();

    colors.list = canvas();
    colors.list_hover = sidebar_hover();
    colors.list_active = sidebar_active();
    colors.list_active_border = border_strong();
    colors.list_even = surface_subtle();
    colors.list_head = surface_subtle();

    colors.table = canvas();
    colors.table_head = surface_subtle();
    colors.table_head_foreground = ink_muted();
    colors.table_row_border = border_subtle();
    colors.table_hover = sidebar_hover();
    colors.table_active = sidebar_active();
    colors.table_active_border = border_strong();

    colors.drag_border = claude_warm();
    colors.drop_target = drop_target_bg();

    colors.slider_bar = accent();
    colors.slider_thumb = surface_elevated();

    colors.danger = danger();
    colors.danger_hover = danger();
    colors.danger_active = danger();
    colors.danger_foreground = accent_ink();

    colors.warning = claude_warm();
    colors.warning_hover = claude_warm();
    colors.warning_active = claude_warm();
    colors.warning_foreground = accent_ink();

    colors.success = accent();
    colors.success_hover = accent_hover();
    colors.success_active = accent_hover();
    colors.success_foreground = accent_ink();

    colors.link = link_blue();
    colors.link_hover = link_blue();
    colors.link_active = link_blue();

    colors.chart_1 = chart_color(0);
    colors.chart_2 = chart_color(1);
    colors.chart_3 = chart_color(2);
    colors.chart_4 = chart_color(3);
    colors.chart_5 = chart_color(4);

    colors.scrollbar = rgba_hsla_parts(0, 0, 0, 0.0).into();
    colors.scrollbar_thumb = border_strong();
    colors.input = border_card();
    colors.title_bar = canvas();
    colors.title_bar_border = border_subtle();
    colors.scrollbar_thumb_hover = ink_muted();
}

/// One line of text that ends in "…" when it does not fit. gpui's `truncate()` turns wrapping
/// off, and an unwrapped text keeps the size of its first measurement, so it can clip at the
/// edge without an ellipsis; clamping a wrapping line truncates at the final width instead.
pub trait SingleLine: gpui::Styled + Sized {
    fn single_line(self) -> Self {
        self.text_ellipsis().line_clamp(1)
    }
}

impl<T: gpui::Styled> SingleLine for T {}
