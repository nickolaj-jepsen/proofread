use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Action, App, Keystroke};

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

pub fn key_cap(action: &dyn Action, cx: &App) -> Option<Kbd> {
    bound_key(action, cx).map(Kbd::new)
}

pub fn key_text(action: &dyn Action, cx: &App) -> Option<String> {
    bound_key(action, cx).map(|key| Kbd::format(&key))
}

fn save_in_field() -> gpui_kit::component::input::Enter {
    gpui_kit::component::input::Enter {
        secondary: true,
        shift: false,
    }
}

pub fn save_cap(cx: &App) -> Option<Kbd> {
    key_cap(&save_in_field(), cx)
}

pub fn save_text(cx: &App) -> String {
    key_text(&save_in_field(), cx).unwrap_or_default()
}

pub fn escape_cap(cx: &App) -> Option<Kbd> {
    key_cap(&gpui_kit::component::input::Escape, cx)
}

pub fn escape_text(cx: &App) -> String {
    key_text(&gpui_kit::component::input::Escape, cx).unwrap_or_default()
}
