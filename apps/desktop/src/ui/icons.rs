use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};

pub const PANEL_LEFT: &str = "icons/panel-left.svg";
pub const SEND: &str = "icons/send.svg";
pub const TRASH: &str = "icons/trash.svg";
pub const PLUS: &str = "icons/plus.svg";
const CIRCLE_X: &str = "icons/circle-x.svg";
const CHEVRON_DOWN: &str = "icons/chevron-down.svg";
const CHECK: &str = "icons/check.svg";
const SEARCH: &str = "icons/search.svg";
const INBOX: &str = "icons/inbox.svg";

const PANEL_LEFT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/></svg>"#;
const SEND_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/></svg>"#;
const TRASH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>"#;
const PLUS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"#;
const CIRCLE_X_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/></svg>"#;
const CHEVRON_DOWN_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;
const CHECK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;
const SEARCH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></svg>"#;
const INBOX_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/></svg>"#;

const ALL_PATHS: &[&str] = &[
    PANEL_LEFT,
    SEND,
    TRASH,
    PLUS,
    CIRCLE_X,
    CHEVRON_DOWN,
    CHECK,
    SEARCH,
    INBOX,
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            PANEL_LEFT => Some(PANEL_LEFT_SVG),
            SEND => Some(SEND_SVG),
            TRASH => Some(TRASH_SVG),
            PLUS => Some(PLUS_SVG),
            CIRCLE_X => Some(CIRCLE_X_SVG),
            CHEVRON_DOWN => Some(CHEVRON_DOWN_SVG),
            CHECK => Some(CHECK_SVG),
            SEARCH => Some(SEARCH_SVG),
            INBOX => Some(INBOX_SVG),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let prefix = if path.is_empty() || path.ends_with('/') {
            path.to_owned()
        } else {
            format!("{path}/")
        };
        Ok(ALL_PATHS
            .iter()
            .filter(|candidate| candidate.starts_with(&prefix))
            .map(|&candidate| SharedString::from(candidate))
            .collect())
    }
}

pub fn icon(path: &'static str, color: Hsla) -> Svg {
    svg().path(path).size(px(15.)).flex_shrink_0().text_color(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_embedded_svg_icons() {
        for &path in ALL_PATHS {
            let bytes = Assets
                .load(path)
                .expect("asset lookup should not fail")
                .expect("embedded icon should exist");
            let text = std::str::from_utf8(&bytes).expect("icon should be valid utf-8");
            assert!(text.starts_with("<svg "), "{path} should start with <svg");
            assert!(
                text.contains(r#"stroke="currentColor""#),
                "{path} should use currentColor stroke"
            );
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }

    #[test]
    fn lists_icons_under_icons_prefix() {
        let listed = Assets.list("icons").unwrap();
        assert_eq!(listed.len(), ALL_PATHS.len());
    }
}
