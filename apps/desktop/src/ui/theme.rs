// Hallmark · redesign: full · scope: app · genre: modern-minimal · theme: claude-reference (by request) · v2.0.0
// Hallmark · pre-emit critique: P5 H5 E5 S5 R5 V5 · cut: removed garden chrome, navbar link button, navbar trash button, and two-line note cards in favor of single-line translucent sidebar, inline @ autocomplete, contextual menus, and elevated Claude composer

use gpui::{App, BoxShadow, Hsla, Rgba, point, px, rgb};
use gpui_component::{ThemeMode, button::ButtonCustomVariant, theme::Theme};

// Claude Code / Claude Desktop reference palette tokens
pub const CANVAS_HEX: u32 = 0xFFFFFF;
pub const SIDEBAR_BG_SOLID_HEX: u32 = 0xF5F4F2;
pub const SURFACE_SUBTLE_HEX: u32 = 0xF8F8F7;
pub const SURFACE_ELEVATED_HEX: u32 = 0xFFFFFF;
pub const SEGMENTED_TRACK_HEX: u32 = 0xEDEDEB;
pub const SEGMENTED_THUMB_HEX: u32 = 0xFFFFFF;
pub const BORDER_SUBTLE_HEX: u32 = 0xEAEAE8;
pub const BORDER_CARD_HEX: u32 = 0xDFDFDC;
pub const BORDER_STRONG_HEX: u32 = 0xC8C8C4;
pub const INK_HEX: u32 = 0x1A1A18;
pub const INK_SECONDARY_HEX: u32 = 0x3F3F3C;
pub const INK_MUTED_HEX: u32 = 0x70706B;
pub const INK_SUBTLE_HEX: u32 = 0x8E8E89;
pub const ACCENT_HEX: u32 = 0x1A1A18;
pub const ACCENT_HOVER_HEX: u32 = 0x333330;
pub const ACCENT_INK_HEX: u32 = 0xFFFFFF;
pub const CLAUDE_WARM_HEX: u32 = 0xC6613F;
pub const DANGER_HEX: u32 = 0xB9382C;
pub const LINK_BLUE_HEX: u32 = 0x2C59B5;

const CHART_PALETTE: [u32; 5] = [
    INK_HEX,
    CLAUDE_WARM_HEX,
    0x5B6B7C,
    0x8A7A63,
    0x3D6B59,
];

// Layout, geometry & typography tokens
pub const WINDOW_WIDTH: f32 = 1280.0;
pub const WINDOW_HEIGHT: f32 = 820.0;
pub const SIDEBAR_WIDTH: f32 = 256.0;
pub const DRAWER_WIDTH: f32 = 380.0;
pub const TOP_BAR_HEIGHT: f32 = 48.0;
pub const SETTINGS_MAX_WIDTH: f32 = 680.0;
pub const MACOS_TRAFFIC_LIGHT_PAD: f32 = 76.0;
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 16.0;
pub const RADIUS_PILL: f32 = 999.0;

pub const FONT_SANS: &str = "SF Pro Text";
pub const FONT_SERIF: &str = "Charter";
pub const FONT_MONO: &str = "Menlo";

const fn rgba_hsla_parts(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

pub fn canvas() -> Hsla {
    rgb(CANVAS_HEX).into()
}

pub fn sidebar_bg() -> Hsla {
    rgba_hsla_parts(243, 242, 240, 0.80).into()
}

pub fn sidebar_bg_solid() -> Hsla {
    rgb(SIDEBAR_BG_SOLID_HEX).into()
}

pub fn sidebar_hover() -> Hsla {
    rgba_hsla_parts(26, 26, 24, 0.055).into()
}

pub fn sidebar_active() -> Hsla {
    rgba_hsla_parts(26, 26, 24, 0.095).into()
}

pub fn surface_subtle() -> Hsla {
    rgb(SURFACE_SUBTLE_HEX).into()
}

pub fn surface_elevated() -> Hsla {
    rgb(SURFACE_ELEVATED_HEX).into()
}

pub fn segmented_track() -> Hsla {
    rgb(SEGMENTED_TRACK_HEX).into()
}

pub fn segmented_thumb() -> Hsla {
    rgb(SEGMENTED_THUMB_HEX).into()
}

pub fn border_sidebar() -> Hsla {
    rgba_hsla_parts(26, 26, 24, 0.10).into()
}

pub fn border_subtle() -> Hsla {
    rgb(BORDER_SUBTLE_HEX).into()
}

pub fn border_card() -> Hsla {
    rgb(BORDER_CARD_HEX).into()
}

pub fn border_strong() -> Hsla {
    rgb(BORDER_STRONG_HEX).into()
}

pub fn ink() -> Hsla {
    rgb(INK_HEX).into()
}

pub fn ink_secondary() -> Hsla {
    rgb(INK_SECONDARY_HEX).into()
}

pub fn ink_muted() -> Hsla {
    rgb(INK_MUTED_HEX).into()
}

pub fn ink_subtle() -> Hsla {
    rgb(INK_SUBTLE_HEX).into()
}

pub fn accent() -> Hsla {
    rgb(ACCENT_HEX).into()
}

pub fn accent_hover() -> Hsla {
    rgb(ACCENT_HOVER_HEX).into()
}

pub fn accent_ink() -> Hsla {
    rgb(ACCENT_INK_HEX).into()
}

pub fn claude_warm() -> Hsla {
    rgb(CLAUDE_WARM_HEX).into()
}

pub fn tint_warm() -> Hsla {
    rgba_hsla_parts(198, 97, 63, 0.10).into()
}

pub fn tint_warm_border() -> Hsla {
    rgba_hsla_parts(198, 97, 63, 0.28).into()
}

pub fn drop_target_bg() -> Hsla {
    rgba_hsla_parts(198, 97, 63, 0.10).into()
}

pub fn drop_target_border() -> Hsla {
    claude_warm()
}

pub fn block_text_color(color: notes_domain::TextColor) -> Hsla {
    match color {
        notes_domain::TextColor::Default => ink(),
        notes_domain::TextColor::Gray => rgb(0x70706B).into(),
        notes_domain::TextColor::Red => rgb(0xB9382C).into(),
        notes_domain::TextColor::Orange => rgb(0xC6613F).into(),
        notes_domain::TextColor::Amber => rgb(0xA16207).into(),
        notes_domain::TextColor::Green => rgb(0x2F6B4F).into(),
        notes_domain::TextColor::Blue => rgb(0x2C59B5).into(),
        notes_domain::TextColor::Purple => rgb(0x6D45A5).into(),
    }
}

pub fn block_highlight_bg(color: notes_domain::TextColor) -> Hsla {
    match color {
        notes_domain::TextColor::Default => rgba_hsla_parts(0, 0, 0, 0.0).into(),
        notes_domain::TextColor::Gray => rgba_hsla_parts(112, 112, 107, 0.12).into(),
        notes_domain::TextColor::Red => rgba_hsla_parts(185, 56, 44, 0.12).into(),
        notes_domain::TextColor::Orange => rgba_hsla_parts(198, 97, 63, 0.13).into(),
        notes_domain::TextColor::Amber => rgba_hsla_parts(161, 98, 7, 0.14).into(),
        notes_domain::TextColor::Green => rgba_hsla_parts(47, 107, 79, 0.13).into(),
        notes_domain::TextColor::Blue => rgba_hsla_parts(44, 89, 181, 0.12).into(),
        notes_domain::TextColor::Purple => rgba_hsla_parts(109, 69, 165, 0.12).into(),
    }
}

pub fn block_selection_bg() -> Hsla {
    rgba_hsla_parts(198, 97, 63, 0.09).into()
}

pub fn danger() -> Hsla {
    rgb(DANGER_HEX).into()
}

pub fn tint_danger() -> Hsla {
    rgba_hsla_parts(185, 56, 44, 0.09).into()
}

pub fn link_blue() -> Hsla {
    rgb(LINK_BLUE_HEX).into()
}

pub fn chart_color(index: usize) -> Hsla {
    rgb(CHART_PALETTE[index % CHART_PALETTE.len()]).into()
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
            .hover(sidebar_active())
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
    theme.mode = ThemeMode::Light;
    theme.font_family = FONT_SANS.into();
    theme.mono_font_family = FONT_MONO.into();
    theme.font_size = px(14.5);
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
    colors.scrollbar_thumb_hover = ink_muted();
}
