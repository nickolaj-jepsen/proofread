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

/// Fixed words that name a key held with the system's main modifier, written
/// as [`key_text`] writes a bound one: `Ctrl+O`, and `⌘O` on macOS. Give the
/// words before the key, the key on each kind of keyboard, and the words after.
#[macro_export]
macro_rules! with_primary_key {
    ($before:literal, $key:literal, $mac_key:literal, $after:literal) => {
        if cfg!(target_os = "macos") {
            concat!($before, "⌘", $mac_key, $after)
        } else {
            concat!($before, "Ctrl+", $key, $after)
        }
    };
}

/// How the interface writes a key that is given the way Linux and Windows
/// write it, where `Ctrl` stands for the system's main modifier:
/// `Ctrl+Shift+D` is `⇧⌘D` on macOS.
pub fn written(key: &str) -> String {
    let (held, key) = match key.strip_suffix("++") {
        Some(held) => (held, "+"),
        None => key.rsplit_once('+').unwrap_or(("", key)),
    };
    let holds = |name: &str| held.split('+').any(|part| part == name);
    let is_mac = cfg!(target_os = "macos");
    let modifiers = gpui_kit::Modifiers {
        control: holds("Ctrl") && !is_mac,
        platform: holds("Ctrl") && is_mac,
        alt: holds("Alt"),
        shift: holds("Shift"),
        function: false,
    };
    let key = match key {
        "Esc" => "escape".to_owned(),
        "Page Down" => "pagedown".to_owned(),
        "Page Up" => "pageup".to_owned(),
        key => key.to_lowercase(),
    };
    Kbd::format(&Keystroke {
        modifiers,
        key,
        key_char: None,
    })
}

#[cfg(test)]
mod tests {
    use super::written;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_key_is_written_as_it_was_given_where_ctrl_is_the_main_modifier() {
        for key in [
            "Ctrl+Shift+D",
            "Ctrl++",
            "Ctrl+Shift+Enter",
            "Esc",
            "Down",
            "]",
            "F1",
        ] {
            assert_eq!(written(key), key);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ctrl_is_written_as_the_command_key_on_macos() {
        let cases = [
            ("Ctrl+Shift+D", "⇧⌘D"),
            ("Ctrl++", "⌘+"),
            ("Esc", "⎋"),
            ("Down", "↓"),
        ];
        for (key, shown) in cases {
            assert_eq!(written(key), shown);
        }
    }
}
