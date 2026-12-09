//! The keys the interface shows, read from the keymap.
//!
//! Every key a control, tooltip or sentence shows is the one [`crate::init`]
//! binds to the action, so a rebound key shows as rebound and nothing keeps a
//! second copy of it. A source scan in the tests fails when a keystroke is
//! parsed from a literal outside [`crate::init`].

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Action, App, Keystroke};

/// The first keystroke the keymap binds `action` to, whichever context it is
/// bound in.
pub(crate) fn bound_key(action: &dyn Action, cx: &App) -> Option<Keystroke> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next_back()?;
    let stroke = binding.keystrokes().first()?;
    Some(Keystroke {
        modifiers: *stroke.modifiers(),
        key: stroke.key().into(),
        key_char: None,
    })
}

/// The key cap for the key `action` is bound to.
pub(crate) fn key_cap(action: &dyn Action, cx: &App) -> Option<Kbd> {
    bound_key(action, cx).map(Kbd::new)
}

/// The key `action` is bound to, as text ("Ctrl+G"), for a sentence or an
/// accessible name.
pub(crate) fn key_text(action: &dyn Action, cx: &App) -> Option<String> {
    bound_key(action, cx).map(|key| Kbd::format(&key))
}

/// The Kit's text-field binding that saves or confirms what is typed.
fn save_in_field() -> gpui_kit::component::input::Enter {
    gpui_kit::component::input::Enter {
        secondary: true,
        shift: false,
    }
}

/// The key that saves what is typed in a text field, as a key cap.
pub(crate) fn save_cap(cx: &App) -> Option<Kbd> {
    key_cap(&save_in_field(), cx)
}

/// The key that saves what is typed in a text field, as text.
pub(crate) fn save_text(cx: &App) -> String {
    key_text(&save_in_field(), cx).unwrap_or_default()
}

/// The key that closes a text field, as a key cap.
pub(crate) fn escape_cap(cx: &App) -> Option<Kbd> {
    key_cap(&gpui_kit::component::input::Escape, cx)
}

/// The key that closes a text field, as text.
pub(crate) fn escape_text(cx: &App) -> String {
    key_text(&gpui_kit::component::input::Escape, cx).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a readable source directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    /// A key the interface shows is read from the keymap. A keystroke parsed
    /// from a literal, or a tooltip that spells "· press <key>", is a second
    /// copy that stays behind when the key is rebound. The panes split into
    /// their own crates are part of the interface too.
    #[test]
    fn no_key_shown_in_the_interface_is_a_literal() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        sources(
            &manifest.join("../proofread-ui-repositories/src"),
            &mut files,
        );
        let own = root.join("keys.rs");
        let mut offenders = Vec::new();
        for file in files.into_iter().filter(|file| *file != own) {
            let text = std::fs::read_to_string(&file).expect("a readable source file");
            for (number, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                if code.contains("Keystroke::parse(") || code.contains("· press ") {
                    offenders.push(format!("{}:{}: {code}", file.display(), number + 1));
                }
            }
        }
        assert!(offenders.is_empty(), "{offenders:#?}");
    }
}
