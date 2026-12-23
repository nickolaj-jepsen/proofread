//! Which programs read the code to find its names, and in which repositories
//! they may.

use gpui_kit::SharedString;
use proofread_language::Language;

/// The setting the palette and the window name when they mean the page.
pub(super) const CODE_NAVIGATION: &str = "code-navigation";

/// The row where the program of this language is chosen.
pub(super) fn language_server_row(language: Language) -> SharedString {
    format!("language-server-{}", language.token()).into()
}
