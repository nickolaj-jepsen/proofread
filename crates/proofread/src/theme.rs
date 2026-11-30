//! Proofread's look: compact, neutral greys, one teal accent, light and dark
//! following the system.
//!
//! The colours live in `theme.json`, two themes in the Kit's own theme-file
//! format, so no screen sets a colour of its own: every surface, border, text
//! and state colour is read from the Kit's theme tokens. The same file carries
//! the highlight tokens the Kit's syntax colouring resolves against, so a later
//! change only has to switch colouring on.
//!
//! The accent is a blue-leaning teal (hue near 195). The green of Reviewed and
//! of added lines (`success`, hue near 140) is a true green, and the two are
//! never used for each other's meaning: the accent marks the one default action
//! and links, and every state that uses green also carries a word or symbol.

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeRegistry};
use gpui_kit::{App, Window, px};

const THEMES: &str = include_str!("theme.json");
const LIGHT: &str = "Proofread Light";
const DARK: &str = "Proofread Dark";

/// The base font size, which is the application's zoom axis: every rem-based
/// size follows it. It keeps the smallest text (three quarters of a rem) at or
/// above 11 px. It is set here and not in the theme file, because a theme file's
/// font size is applied again on every light or dark change and would undo a
/// zoom.
pub(crate) const BASE_FONT_SIZE: f32 = 15.;

/// Install the themes, make them the light and dark pair, and apply the one
/// the system is showing.
pub(crate) fn install(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEMES)
        .expect("theme.json is a valid theme file");
    let registry = ThemeRegistry::global(cx);
    let light = registry
        .themes()
        .get(LIGHT)
        .cloned()
        .expect("a light theme");
    let dark = registry.themes().get(DARK).cloned().expect("a dark theme");
    Theme::update(cx, |theme| {
        theme.light_theme = Rc::clone(&light);
        theme.dark_theme = Rc::clone(&dark);
        theme.font_size = px(BASE_FONT_SIZE);
    });
    Theme::change(cx.window_appearance(), None, cx);
}

/// Follow the window's light or dark appearance now and whenever the system
/// changes it.
pub(crate) fn follow_system(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    window
        .observe_window_appearance(|window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, WindowAppearance};

    #[gpui_kit::test]
    fn the_light_and_dark_themes_are_installed_and_switching_keeps_the_zoom(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            assert_eq!(Theme::global(cx).theme_name().as_ref(), LIGHT);
            assert_eq!(Theme::global(cx).font_size, px(BASE_FONT_SIZE));

            Theme::update(cx, |theme| theme.font_size = px(20.));
            Theme::change(WindowAppearance::Dark, None, cx);
            let theme = Theme::global(cx);
            assert!(theme.is_dark());
            assert_eq!(theme.theme_name().as_ref(), DARK);
            assert_eq!(theme.font_size, px(20.), "a zoom survives a theme change");
            assert!(
                theme.highlight_theme.appearance.is_dark(),
                "the highlight tokens follow the mode"
            );

            Theme::change(WindowAppearance::Light, None, cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.theme_name().as_ref(), LIGHT);
            assert!(!theme.highlight_theme.appearance.is_dark());
            assert_eq!(theme.font_size, px(20.));
        });
    }
}
