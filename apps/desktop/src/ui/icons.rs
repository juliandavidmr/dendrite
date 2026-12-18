use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};

pub const PANEL_LEFT: &str = "icons/panel-left.svg";
pub const SEND: &str = "icons/send.svg";
pub const TRASH: &str = "icons/trash.svg";
pub const PLUS: &str = "icons/plus.svg";
const CIRCLE_X: &str = "icons/circle-x.svg";

const PANEL_LEFT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/></svg>"#;
const SEND_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/></svg>"#;
const TRASH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>"#;
const PLUS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"#;
const CIRCLE_X_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/></svg>"#;

const ALL_PATHS: &[&str] = &[PANEL_LEFT, SEND, TRASH, PLUS, CIRCLE_X];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            PANEL_LEFT => Some(PANEL_LEFT_SVG),
            SEND => Some(SEND_SVG),
            TRASH => Some(TRASH_SVG),
            PLUS => Some(PLUS_SVG),
            CIRCLE_X => Some(CIRCLE_X_SVG),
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
        for &path in &[PANEL_LEFT, SEND, TRASH, PLUS, CIRCLE_X] {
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
