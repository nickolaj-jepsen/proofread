//! The keys the interface shows, read from the keymap.
//!
//! Every key a control, tooltip or sentence shows is the one the window's
//! `init` binds to the action, so a rebound key shows as rebound and nothing
//! keeps a second copy of it. This crate owns only that reading: the bindings,
//! their key contexts and the actions stay with the window. A source scan in
//! `proofread`'s tests fails when the interface parses a keystroke from a
//! literal.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Action, App, Keystroke};

/// The first keystroke the keymap binds `action` to, whichever context it is
/// bound in.
pub fn bound_key(action: &dyn Action, cx: &App) -> Option<Keystroke> {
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
pub fn key_cap(action: &dyn Action, cx: &App) -> Option<Kbd> {
    bound_key(action, cx).map(Kbd::new)
}

/// The key `action` is bound to, as text ("Ctrl+G"), for a sentence or an
/// accessible name.
pub fn key_text(action: &dyn Action, cx: &App) -> Option<String> {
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
pub fn save_cap(cx: &App) -> Option<Kbd> {
    key_cap(&save_in_field(), cx)
}

/// The key that saves what is typed in a text field, as text.
pub fn save_text(cx: &App) -> String {
    key_text(&save_in_field(), cx).unwrap_or_default()
}

/// The key that closes a text field, as a key cap.
pub fn escape_cap(cx: &App) -> Option<Kbd> {
    key_cap(&gpui_kit::component::input::Escape, cx)
}

/// The key that closes a text field, as text.
pub fn escape_text(cx: &App) -> String {
    key_text(&gpui_kit::component::input::Escape, cx).unwrap_or_default()
}
