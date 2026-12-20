//! The page with every key, and the key that opens it.

use super::*;

const SEARCH: &str = "proofread-shortcut-search";

fn row(words: &str) -> String {
    format!("proofread-shortcut/{words}")
}

fn rows(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|row| row.visible())
        .filter(|row| {
            row.path()
                .last()
                .is_some_and(|id| id.to_string().starts_with("proofread-shortcut/"))
        })
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn a_question_mark_opens_the_keys_at_their_search(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    for from in ["the file list", "the diff", "the Finish panel"] {
        match from {
            "the diff" => {
                reviewer.press(cx, "n");
                reviewer.press(cx, "enter");
            }
            "the Finish panel" => {
                reviewer.press(cx, "s");
                reviewer.until(cx, from, |window| shows(window, "proofread-finish"));
            }
            _ => {}
        }
        let before = reviewer.frame(cx, focus_of);
        reviewer.press(cx, "?");
        assert!(reviewer.frame(cx, is_open), "from {from}");
        assert!(reviewer.keyboard_is_in(cx, SEARCH), "from {from}");
        assert!(reviewer.frame(cx, |window| shows(window, &row("Settings"))));
        reviewer.press(cx, "escape");
        reviewer.until(cx, "the review", |window| !is_open(window));
        assert_eq!(reviewer.frame(cx, focus_of), before, "from {from}");
    }

    support::run_command_via(cx, reviewer.handle, "Keyboard shortcuts…");
    cx.run_until_parked();
    assert!(
        reviewer.keyboard_is_in(cx, SEARCH),
        "the command does it too"
    );
    reviewer.press(cx, "escape");
    reviewer.press(cx, "secondary-,");
    assert!(!reviewer.frame(cx, |window| shows(window, SEARCH)));
    reviewer.click_named(cx, "Keyboard");
    assert!(reviewer.frame(cx, |window| shows(window, SEARCH)));
}

#[gpui_kit::test]
fn a_question_mark_is_text_in_a_text_field(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.press(cx, "n");
    reviewer.press(cx, "c");
    reviewer.until(cx, "the composer", |window| {
        shows(window, "proofread-composer-scope-line")
    });
    cx.update_window(reviewer.handle, |_, window, cx| {
        window.press("?", cx);
        window.input("why?", cx);
        window.render_frame(cx);
        assert!(!is_open(window));
        let field = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|field| field.focused() == Some(true))
            .expect("the composer's field");
        assert!(field.value().is_some_and(|text| text.contains("why?")));
    })
    .expect("type");
}

#[gpui_kit::test]
fn the_keys_are_searched_by_words_and_by_key(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.press(cx, "?");
    reviewer.write(cx, "next file");
    assert_eq!(
        reviewer.frame(cx, rows),
        [
            format!(
                "Next file: ], {} in the file list",
                proofread_keys::written("Down")
            ),
            format!(
                "Next file of the selected group: {}",
                proofread_keys::written("Right")
            )
        ]
    );
    reviewer.press(cx, "escape");
    assert!(reviewer.frame(cx, is_open), "Esc clears the search first");
    reviewer.write(
        cx,
        if cfg!(target_os = "macos") {
            "cmd+g"
        } else {
            "ctrl+g"
        },
    );
    assert_eq!(
        reviewer.frame(cx, rows),
        [format!("Go to file: {}", proofread_keys::written("Ctrl+G"))]
    );
    reviewer.press(cx, "escape");
    reviewer.write(cx, "teleport");
    reviewer.frame(cx, |window| {
        assert_eq!(rows(window), [""; 0]);
        assert_eq!(
            label_of(window, "proofread-shortcut-none").as_deref(),
            Some("No shortcut matches.")
        );
    });
    reviewer.press(cx, "escape");
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the review", |window| !is_open(window));
}

#[gpui_kit::test]
fn the_search_of_the_settings_finds_a_key_too(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.press(cx, "secondary-,");
    reviewer.write(cx, "tip to tip");
    reviewer.until(cx, "the one key", |window| {
        rows(window)
            == [format!(
                "Switch the branch comparison between merge base and tip to tip: {}",
                proofread_keys::written("Ctrl+Shift+T")
            )]
    });
    reviewer.press(cx, "escape");
    reviewer.write(cx, "key bindings");
    reviewer.until(cx, "the page", |window| rows(window).len() > 5);
}

#[gpui_kit::test]
fn a_page_asked_for_as_a_whole_points_at_none_of_its_rows(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.press(cx, "secondary-,");
    reviewer.write(cx, "theme");
    reviewer.press(cx, "secondary-k");
    reviewer.write(cx, "Settings: files on this device");
    reviewer.press(cx, "enter");
    let open = "proofread-files-open/preferences-file";
    reviewer.until(cx, "the page", |window| shows(window, open));
    // Not on what would start an editor with a second Enter.
    let focused = reviewer.frame(cx, focus_of).expect("the keyboard");
    assert!(
        focused.contains("settings-sidebar") && focused.ends_with("Name(\"input-state\")]"),
        "{focused}"
    );
}
