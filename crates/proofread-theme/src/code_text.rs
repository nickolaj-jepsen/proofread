use std::cell::LazyCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::{App, Global, SharedString, TextSystem, font, px};

use crate::{BASE_FONT_SIZE, CODE};

pub(crate) const NORMAL_SIZE: u16 = 100;

/// What code is set in when the chosen font is not installed, in this order:
/// the one the theme names, then what Linux desktops usually have.
const STAND_INS: [&str; 5] = [
    "JetBrains Mono",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
];

/// No font has this name, so it resolves to what any missing font does.
const NO_SUCH_FONT: &str = "proofread-font-that-is-not-installed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeFont {
    pub chosen: SharedString,
    /// Another one when the chosen font is not installed.
    pub used: SharedString,
}

struct CodeText {
    font: CodeFont,
    size: u16,
}

impl Global for CodeText {}

pub fn code_font(cx: &App) -> CodeFont {
    cx.try_global::<CodeText>().map_or_else(
        || {
            let family = Theme::global(cx).mono_font_family.clone();
            CodeFont {
                chosen: family.clone(),
                used: family,
            }
        },
        |text| text.font.clone(),
    )
}

/// The Kit reads the code's size as a share of 16 and scales it with the zoom.
pub(crate) fn size_for_the_kit(percent: u16) -> f32 {
    16. * CODE / BASE_FONT_SIZE * f32::from(percent) / 100.
}

/// Sets the font of code and its size in percent of the normal one, in the
/// light and the dark theme, so that a change between them keeps both.
pub fn set_code_text(family: &str, percent: u16, cx: &mut App) {
    let chosen = cx.try_global::<CodeText>();
    if chosen.is_some_and(|text| text.font.chosen == family && text.size == percent) {
        return;
    }
    let used = usable(family, cx.text_system());
    let size = size_for_the_kit(percent);
    cx.set_global(CodeText {
        font: CodeFont {
            chosen: family.to_owned().into(),
            used: used.clone(),
        },
        size: percent,
    });
    let dressed = |theme: &Rc<ThemeConfig>| {
        let mut theme = ThemeConfig::clone(theme);
        theme.mono_font_family = Some(used.clone());
        theme.mono_font_size = Some(size);
        Rc::new(theme)
    };
    Theme::update(cx, |theme| {
        theme.light_theme = dressed(&theme.light_theme);
        theme.dark_theme = dressed(&theme.dark_theme);
        theme.mono_font_family = used.clone();
        theme.mono_font_size = px(size); // house-lint: allow raw-px the Kit's own unit for the size of code
    });
}

/// The family itself where nothing tells the fonts apart, as in a test.
fn usable(family: &str, fonts: &TextSystem) -> SharedString {
    let names = LazyCell::new(|| fonts.all_font_names());
    std::iter::once(family)
        .chain(STAND_INS)
        .find(|candidate| {
            is_not_the_fallback(candidate, fonts) || names.iter().any(|name| name == candidate)
        })
        .unwrap_or(family)
        .to_owned()
        .into()
}

/// Not true of the one installed font that a missing font resolves to.
fn is_not_the_fallback(family: &str, fonts: &TextSystem) -> bool {
    fonts.resolve_font(&font(family.to_owned())) != fonts.resolve_font(&font(NO_SUCH_FONT))
}

/// The installed families whose letters are all as wide, or every family where
/// none is. It opens every font, so it is not for the interface's thread.
pub fn fixed_width_fonts(fonts: &Arc<TextSystem>) -> Vec<SharedString> {
    let names: Vec<SharedString> = fonts
        .all_font_names()
        .into_iter()
        .filter(|name| !name.starts_with('.'))
        .map(SharedString::from)
        .collect();
    let width = |family: &str, letter| {
        let id = fonts.resolve_font(&font(family.to_owned()));
        fonts.advance(id, px(100.), letter).ok() // house-lint: allow raw-px two letters are measured against each other
    };
    let fixed: Vec<SharedString> = names
        .iter()
        .filter(|name| width(name, 'i').is_some_and(|narrow| Some(narrow) == width(name, 'm')))
        .cloned()
        .collect();
    if fixed.is_empty() { names } else { fixed }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, WindowAppearance};

    use super::*;

    #[gpui_kit::test]
    fn the_font_and_size_of_code_survive_a_change_between_light_and_dark(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::install(cx);
            let normal = Theme::global(cx).mono_font_size;
            set_code_text("Fira Code", 120, cx);
            for appearance in [WindowAppearance::Dark, WindowAppearance::Light] {
                Theme::change(appearance, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.mono_font_family, "Fira Code");
                assert!((theme.mono_font_size / normal - 1.2).abs() < 0.001);
            }
            assert_eq!(code_font(cx).used, "Fira Code");
            set_code_text("Fira Code", 100, cx);
            assert_eq!(Theme::global(cx).mono_font_size, normal);
        });
    }
}
