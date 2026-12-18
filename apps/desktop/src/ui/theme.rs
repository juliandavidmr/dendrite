// Hallmark · redesign: full · scope: app · genre: editorial · theme: garden (dealt 1/3) · v2.0.0

use gpui::{App, Hsla, Rgba, px, rgb};
use gpui_component::{
    ThemeMode,
    button::ButtonCustomVariant,
    theme::Theme,
};

// Garden palette tokens (warm oat paper + deep botanical ink + restrained leaf-green accent)
pub const PAPER_HEX: u32 = 0xF4F0E6;
pub const PAPER_2_HEX: u32 = 0xECE7DA;
pub const PAPER_3_HEX: u32 = 0xE2DBC9;
pub const INK_HEX: u32 = 0x1D2B22;
pub const INK_2_HEX: u32 = 0x344439;
pub const MUTED_HEX: u32 = 0x5E6B61;
pub const RULE_HEX: u32 = 0xD8D2C2;
pub const RULE_2_HEX: u32 = 0xB5B4A4;
pub const ACCENT_HEX: u32 = 0x2E6F40;
pub const ACCENT_HOVER_HEX: u32 = 0x255B34;
pub const ACCENT_INK_HEX: u32 = 0xF7F5EE;
pub const CLAY_INK_HEX: u32 = 0x8C4520;

const CHART_PALETTE: [u32; 5] = [
    ACCENT_HEX,
    CLAY_INK_HEX,
    0x5E7A65,
    0xA88542,
    0x2B4C3F,
];

// Layout & geometry tokens
pub const WINDOW_WIDTH: f32 = 1240.0;
pub const WINDOW_HEIGHT: f32 = 820.0;
pub const SIDEBAR_WIDTH: f32 = 264.0;
pub const DRAWER_WIDTH: f32 = 380.0;
pub const TOP_BAR_HEIGHT: f32 = 44.0;
pub const WRITING_MAX_WIDTH: f32 = 740.0;
pub const SETTINGS_MAX_WIDTH: f32 = 680.0;
pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS_MD: f32 = 6.0;
pub const RADIUS_PILL: f32 = 999.0;

pub fn paper() -> Hsla {
    rgb(PAPER_HEX).into()
}

pub fn paper_2() -> Hsla {
    rgb(PAPER_2_HEX).into()
}

pub fn paper_3() -> Hsla {
    rgb(PAPER_3_HEX).into()
}

pub fn ink() -> Hsla {
    rgb(INK_HEX).into()
}

pub fn ink_2() -> Hsla {
    rgb(INK_2_HEX).into()
}

pub fn muted() -> Hsla {
    rgb(MUTED_HEX).into()
}

pub fn rule() -> Hsla {
    rgb(RULE_HEX).into()
}

pub fn rule_2() -> Hsla {
    rgb(RULE_2_HEX).into()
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

pub fn tint_moss() -> Hsla {
    Rgba {
        r: 46.0 / 255.0,
        g: 111.0 / 255.0,
        b: 64.0 / 255.0,
        a: 0.10,
    }
    .into()
}

pub fn tint_clay() -> Hsla {
    Rgba {
        r: 162.0 / 255.0,
        g: 86.0 / 255.0,
        b: 44.0 / 255.0,
        a: 0.11,
    }
    .into()
}

pub fn clay_ink() -> Hsla {
    rgb(CLAY_INK_HEX).into()
}

pub fn chart_color(index: usize) -> Hsla {
    rgb(CHART_PALETTE[index % CHART_PALETTE.len()]).into()
}

pub fn pill_button(selected: bool, cx: &App) -> ButtonCustomVariant {
    if selected {
        ButtonCustomVariant::new(cx)
            .color(tint_moss())
            .foreground(accent())
            .border(accent())
            .hover(tint_moss())
            .active(tint_moss())
    } else {
        ButtonCustomVariant::new(cx)
            .color(paper_2())
            .foreground(ink_2())
            .border(rule_2())
            .hover(paper_3())
            .active(paper_3())
    }
}

pub fn subtle_button(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(paper())
        .foreground(ink())
        .border(rule_2())
        .hover(paper_3())
        .active(paper_3())
}

pub fn clay_button(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(tint_clay())
        .foreground(clay_ink())
        .border(clay_ink())
        .hover(tint_clay())
        .active(tint_clay())
}

/// Apply the Garden palette to `gpui_component`'s global theme at app startup.
pub fn install(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.mode = ThemeMode::Light;
    theme.radius = px(RADIUS_MD);
    theme.radius_lg = px(8.0);
    theme.shadow = false;
    theme.font_size = px(15.0);

    let colors = &mut theme.colors;
    colors.background = paper();
    colors.foreground = ink();
    colors.border = rule();
    colors.input = rule_2();
    colors.ring = accent();
    colors.caret = accent();
    colors.selection = tint_moss();

    colors.primary = accent();
    colors.primary_hover = accent_hover();
    colors.primary_active = accent_hover();
    colors.primary_foreground = accent_ink();

    colors.secondary = paper_2();
    colors.secondary_hover = paper_3();
    colors.secondary_active = paper_3();
    colors.secondary_foreground = ink();

    colors.accent = paper_3();
    colors.accent_foreground = ink();

    colors.muted = paper_2();
    colors.muted_foreground = muted();

    colors.popover = paper();
    colors.popover_foreground = ink();

    colors.sidebar = paper_2();
    colors.sidebar_foreground = ink();
    colors.sidebar_border = rule();
    colors.sidebar_accent = paper_3();
    colors.sidebar_accent_foreground = ink();
    colors.sidebar_primary = accent();
    colors.sidebar_primary_foreground = accent_ink();

    colors.list = paper();
    colors.list_hover = paper_3();
    colors.list_active = paper_3();
    colors.list_active_border = accent();
    colors.list_even = paper_2();
    colors.list_head = paper_2();

    colors.table = paper();
    colors.table_head = paper_2();
    colors.table_head_foreground = muted();
    colors.table_row_border = rule();
    colors.table_hover = paper_3();
    colors.table_active = paper_3();
    colors.table_active_border = accent();

    colors.slider_bar = accent();
    colors.slider_thumb = paper();

    colors.danger = clay_ink();
    colors.danger_hover = clay_ink();
    colors.danger_active = clay_ink();
    colors.danger_foreground = accent_ink();

    colors.warning = clay_ink();
    colors.warning_hover = clay_ink();
    colors.warning_active = clay_ink();
    colors.warning_foreground = accent_ink();

    colors.success = accent();
    colors.success_hover = accent_hover();
    colors.success_active = accent_hover();
    colors.success_foreground = accent_ink();

    colors.link = accent();
    colors.link_hover = accent_hover();
    colors.link_active = accent_hover();

    colors.chart_1 = chart_color(0);
    colors.chart_2 = chart_color(1);
    colors.chart_3 = chart_color(2);
    colors.chart_4 = chart_color(3);
    colors.chart_5 = chart_color(4);

    colors.scrollbar = paper_2();
    colors.scrollbar_thumb = rule_2();
    colors.scrollbar_thumb_hover = muted();
}
