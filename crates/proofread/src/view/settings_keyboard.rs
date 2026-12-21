//! Every key, from the live key map and in the words of the command registry.

use gpui_kit::component::input::{
    Enter, Escape, IndentInline, Input, InputEvent, InputState, OutdentInline, Paste,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::{Action, Keystroke, SharedString};
use proofread_theme::{SMALL, at_base};

use super::commands::COMMANDS;
use super::settings_pages::{SettingsPages, element_id, heading, row_id};
use super::*;

/// The setting the palette names when it means the page.
pub(super) const KEYBOARD: &str = "keyboard";

/// Where it stands among the pages.
pub(super) const PAGE: usize = super::settings_pages::FIRST_PAGES - 2;

const TITLE: &str = "Keyboard";

/// What the search of the settings finds the page itself by.
const PAGE_WORDS: &str = "keyboard shortcuts, keys, key bindings";

const SEARCH: &str = "Search by name or key";

enum Entry {
    /// What the registry calls it, and the action it has there.
    Command(&'static str),
    Act(&'static str, fn() -> Box<dyn Action>),
}

use Entry::{Act, Command};

/// Everything a key does, under where it counts.
const PLACES: [(&str, &[Entry]); 7] = [
    (
        "Everywhere",
        &[
            Act("Commands", || Box::new(crate::OpenCommandPalette)),
            Command("keyboard-shortcuts"),
            Command("settings"),
            #[cfg(target_os = "macos")]
            Command("close-window"),
            Command("open-repository"),
            Command("switch-repository"),
            Command("switch-review"),
            Command("review-pull-request"),
            Command("compare-branches"),
            Command("check-out-branch"),
            Command("fetch-repository"),
            Command("choose-worktree"),
            Command("inspect-ref"),
            Command("toggle-sidebar"),
            #[cfg(target_os = "macos")]
            Command("minimize-window"),
            #[cfg(target_os = "macos")]
            Command("toggle-full-screen"),
            Command("zoom-in"),
            Command("zoom-out"),
            Command("reset-zoom"),
            Command("quit"),
        ],
    ),
    (
        "Reading",
        &[
            Command("next-file"),
            Command("previous-file"),
            Command("next-change"),
            Command("previous-change"),
            Command("go-to-file"),
            Command("open-in-editor"),
            Command("mark-reviewed"),
            Command("unreview"),
            Command("switch-files-view"),
            Command("switch-diff-layout"),
            Command("switch-whitespace"),
            Command("select-next-line"),
            Command("select-previous-line"),
            Command("extend-selection-down"),
            Command("extend-selection-up"),
            Act("Go from the file list to the diff", || {
                Box::new(crate::FocusDiff)
            }),
            Act("Go from the diff to the file list", || {
                Box::new(crate::FocusFileList)
            }),
            Act("Next file of the selected group", || {
                Box::new(crate::ShowNextGroupMember)
            }),
            Act("Previous file of the selected group", || {
                Box::new(crate::ShowPreviousGroupMember)
            }),
            Command("show-review-context"),
            Command("switch-branch-comparison"),
            Command("update-review"),
            Command("review-whats-new"),
        ],
    ),
    (
        "Names in code",
        &[
            Command("go-to-definition"),
            Command("show-uses"),
            Command("go-back"),
            Command("go-forward"),
            Act("Next name of the line, or next definition", || {
                Box::new(crate::NextName)
            }),
            Act("Previous name of the line, or previous definition", || {
                Box::new(crate::PreviousName)
            }),
            Act("Look up the chosen name", || Box::new(crate::ChooseName)),
            Act("Stop choosing a name", || Box::new(crate::LeaveNames)),
            Act("Close the definition", || Box::new(crate::CloseCodeCard)),
            Act("Close the definitions and uses", || {
                Box::new(crate::LeaveSource)
            }),
        ],
    ),
    (
        "Findings and threads",
        &[
            Command("write-line-finding"),
            Command("write-file-finding"),
            Command("edit-finding"),
            Command("next-finding"),
            Command("next-thread"),
            Act("Post the reply you are asked about", || {
                Box::new(crate::PostReply)
            }),
            Act("Go back to the reply you are asked about", || {
                Box::new(crate::BackToReply)
            }),
        ],
    ),
    (
        "Finishing",
        &[
            Command("submit-review"),
            Command("verdict-comment"),
            Command("verdict-approve"),
            Command("verdict-request-changes"),
            Command("send-review"),
            Act("Close Finish review", || Box::new(crate::CloseFinishReview)),
        ],
    ),
    (
        "History",
        &[
            Command("review-selected-commit"),
            Act("Open the menu of the selected commit or branch", || {
                Box::new(crate::OpenReviewMenu)
            }),
            Act("Extend the range of commits down", || {
                Box::new(crate::ExtendRangeDown)
            }),
            Act("Extend the range of commits up", || {
                Box::new(crate::ExtendRangeUp)
            }),
            Act("Leave the range of commits", || Box::new(crate::ClearRange)),
            Act("Next branch tip", || Box::new(crate::SelectNextRefTip)),
            Act("Previous branch tip", || {
                Box::new(crate::SelectPreviousRefTip)
            }),
            Act("Show or hide the sidebar's selected branch", || {
                Box::new(crate::SidebarToggleEye)
            }),
            Command("load-more-history"),
            Command("search-history"),
            Act(
                "Search only the commits on the sidebar's selected branch",
                || Box::new(crate::SidebarToggleSearch),
            ),
            Command("next-parent"),
            Command("previous-parent"),
            Command("follow-file"),
            Command("return-to-review"),
        ],
    ),
    (
        "Text fields",
        &[
            Act("Save the finding, or review the reply", || {
                Box::new(Enter {
                    secondary: true,
                    shift: false,
                })
            }),
            Act("Close the finding or the reply and keep its text", || {
                Box::new(Escape)
            }),
            Act("Continue the list", || {
                Box::new(Enter {
                    secondary: false,
                    shift: false,
                })
            }),
            Act("A new line without a list item", || {
                Box::new(Enter {
                    secondary: false,
                    shift: true,
                })
            }),
            Act("Indent the list item", || Box::new(IndentInline)),
            Act("Outdent the list item", || Box::new(OutdentInline)),
            Act("Bold", || Box::new(proofread_ui_text::ToggleBold)),
            Act("Italic", || Box::new(proofread_ui_text::ToggleItalic)),
            Act("Code", || Box::new(proofread_ui_text::ToggleCode)),
            Act("Make the selected words a link to a copied address", || {
                Box::new(Paste)
            }),
        ],
    ),
];

impl Entry {
    fn said(&self) -> Option<(&'static str, Box<dyn Action>)> {
        match self {
            Command(id) => {
                let command = COMMANDS.iter().find(|command| command.id == *id)?;
                let words = command.name.trim_end_matches('…');
                Some((words, command.bound_action()?))
            }
            Act(words, action) => Some((words, action())),
        }
    }
}

/// One key of an action, with where it counts when the action's other keys
/// count elsewhere too.
#[derive(Clone)]
struct BoundKey {
    stroke: Keystroke,
    shown: String,
    place: Option<&'static str>,
}

#[derive(Clone)]
struct Shortcut {
    words: &'static str,
    keys: Vec<BoundKey>,
    /// All that it is found by.
    found_by: String,
}

impl Shortcut {
    fn label(&self) -> String {
        let keys: Vec<String> = self.keys.iter().map(BoundKey::said).collect();
        format!("{}: {}", self.words, keys.join(", "))
    }

    fn is_key(&self, query: &str) -> bool {
        self.keys
            .iter()
            .any(|key| key.shown.to_lowercase() == query || key.stroke.key.to_lowercase() == query)
    }

    fn has_phrase(&self, query: &str) -> bool {
        self.found_by.contains(query)
    }

    fn has_words(&self, query: &str) -> bool {
        query
            .split_whitespace()
            .all(|word| self.found_by.contains(word))
    }
}

impl BoundKey {
    fn said(&self) -> String {
        match self.place {
            Some(place) => format!("{} {place}", self.shown),
            None => self.shown.clone(),
        }
    }
}

type Found = Vec<(&'static str, Vec<Shortcut>)>;

/// The last bound first, as it is the one every other place shows.
fn bound_keys(action: &dyn Action, cx: &App) -> Vec<BoundKey> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let mut keys: Vec<(BoundKey, Vec<String>)> = Vec::new();
    for binding in keymap.bindings_for_action(action).rev() {
        let Some(stroke) = binding.keystrokes().first() else {
            continue;
        };
        let stroke = Keystroke {
            modifiers: *stroke.modifiers(),
            key: stroke.key().into(),
            key_char: None,
        };
        let shown = Kbd::format(&stroke);
        let context = binding
            .predicate()
            .map(|context| context.to_string())
            .unwrap_or_default();
        match keys.iter_mut().find(|(key, _)| key.shown == shown) {
            Some((_, contexts)) => contexts.push(context),
            None => {
                let key = BoundKey {
                    stroke,
                    shown,
                    place: None,
                };
                keys.push((key, vec![context]));
            }
        }
    }
    let only_in_the_list =
        |contexts: &[String]| contexts.iter().all(|it| it == crate::FILES_KEY_CONTEXT);
    let is_mixed = keys.iter().any(|(_, contexts)| !only_in_the_list(contexts));
    keys.into_iter()
        .map(|(key, contexts)| BoundKey {
            place: (is_mixed && only_in_the_list(&contexts)).then_some("in the file list"),
            ..key
        })
        .collect()
}

fn shortcuts(cx: &App) -> Found {
    PLACES
        .iter()
        .map(|(place, entries)| {
            let rows = entries.iter().filter_map(|entry| {
                let (words, action) = entry.said()?;
                let keys = bound_keys(action.as_ref(), cx);
                if keys.is_empty() {
                    return None;
                }
                let said: Vec<String> = keys.iter().map(BoundKey::said).collect();
                Some(Shortcut {
                    words,
                    found_by: format!("{words} {} {place}", said.join(" ")).to_lowercase(),
                    keys,
                })
            });
            (*place, rows.collect())
        })
        .collect()
}

/// A key typed as it is shown finds what that key does. Anything else is
/// looked for in the words, the keys and the place, as it is typed and then
/// word by word.
fn matching(all: Found, query: &str) -> Found {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return all;
    }
    let as_key = typed_as_shown(&query, cfg!(target_os = "macos"));
    let ways: [fn(&Shortcut, &str) -> bool; 3] =
        [Shortcut::is_key, Shortcut::has_phrase, Shortcut::has_words];
    let is_found = |by: &fn(&Shortcut, &str) -> bool| {
        let mut rows = all.iter().flat_map(|(_, rows)| rows);
        rows.any(|row| by(row, &as_key))
    };
    let Some(by) = ways.into_iter().find(is_found) else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|(place, mut rows)| {
            rows.retain(|row| by(row, &as_key));
            (!rows.is_empty()).then_some((place, rows))
        })
        .collect()
}

/// A key typed in words, as the rows show it: `ctrl-b` is `ctrl+b`, and on
/// macOS, where the rows show the keys' signs, `cmd+shift+d` is `⇧⌘d`.
fn typed_as_shown(query: &str, is_mac: bool) -> String {
    if !is_mac {
        return query.replace("ctrl-", "ctrl+").replace("shift-", "shift+");
    }
    const HELD: [(&[&str], char); 4] = [
        (&["ctrl", "control"], '⌃'),
        (&["alt", "opt", "option"], '⌥'),
        (&["shift"], '⇧'),
        (&["cmd", "command"], '⌘'),
    ];
    let mut held: Vec<&str> = query.split(['+', '-']).collect();
    let key = held.pop().unwrap_or_default();
    let is_held = |part: &&str| HELD.iter().any(|(names, _)| names.contains(part));
    if held.is_empty() || key.is_empty() || !held.iter().all(is_held) {
        return query.to_owned();
    }
    let signs = HELD
        .iter()
        .filter(|(names, _)| held.iter().any(|part| names.contains(part)));
    let mut shown: String = signs.map(|(_, sign)| *sign).collect();
    shown.push_str(match key {
        "enter" | "return" => "⏎",
        "esc" | "escape" => "⎋",
        "backspace" | "delete" => "⌫",
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        key => key,
    });
    shown
}

fn is_the_page(searched: &str) -> bool {
    searched.chars().count() > 2 && PAGE_WORDS.contains(&searched.to_lowercase())
}

pub(super) struct Shortcuts {
    search: Entity<InputState>,
    _typed: Subscription,
}

impl Shortcuts {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPages>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH));
        let typed = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            search,
            _typed: typed,
        }
    }
}

impl SettingsPages {
    pub(super) fn keyboard_page(&self, cx: &App) -> SettingPage {
        let typed = self.shortcuts.search.read(cx).value();
        // What the search of the settings found the page by is all it shows.
        let searched = self.state.read(cx).query(cx);
        let mut found = shortcuts(cx);
        if !is_the_page(&searched) {
            found = matching(found, &searched);
        }
        let is_searched_for = !found.is_empty();
        let found = matching(found, &typed);
        let none = found.is_empty();
        let groups = found.into_iter().map(|(place, rows)| {
            // They are the ones it found, so it is to find them here too.
            SettingGroup::new().item(
                SettingItem::render(move |_, _, cx| place_of_keys(place, &rows, cx))
                    .keywords([searched.clone()]),
            )
        });
        self.page(TITLE, IconName::Keyboard)
            .group(
                SettingGroup::new()
                    .item(self.shortcut_search(is_searched_for.then(|| searched.clone()), none)),
            )
            .groups(groups)
    }

    fn shortcut_search(&self, searched: Option<SharedString>, none: bool) -> SettingItem {
        let about = "Keys cannot be changed yet.";
        let field = self.field(KEYBOARD.into(), TITLE.into(), about.to_owned());
        let search = self.shortcuts.search.clone();
        SettingItem::render(move |_, _, cx| {
            let escaped = search.clone();
            let muted = cx.theme().muted_foreground;
            field(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Esc clears a search before it closes the settings.
                    .on_action(move |_: &Escape, window, cx| {
                        if escaped.read(cx).value().is_empty() {
                            cx.propagate();
                        } else {
                            escaped.update(cx, |search, cx| search.clean(window, cx));
                        }
                    })
                    .child(
                        Input::new(&search)
                            .id("proofread-shortcut-search")
                            .small()
                            .prefix(IconName::Search)
                            .aria_label("Search the shortcuts by name or key"),
                    )
                    .child(div().text_size(SMALL).text_color(muted).child(about))
                    .when(none, |search| {
                        let words = "No shortcut matches.";
                        search.child(
                            div()
                                .id("proofread-shortcut-none")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(words)
                                .pt_2()
                                .text_sm()
                                .child(words),
                        )
                    }),
            )
        })
        .id(row_id(KEYBOARD))
        .keywords(std::iter::once(PAGE_WORDS.into()).chain(searched))
    }
}

fn place_of_keys(place: &'static str, rows: &[Shortcut], cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(heading(place, cx))
        .child(
            div()
                .id(element_id("proofread-shortcuts", place))
                .role(Role::List)
                .aria_label(place)
                .flex()
                .flex_col()
                .children(rows.iter().map(|row| shortcut_row(row, cx))),
        )
        .into_any_element()
}

/// The keys go under the words where both do not fit in one line.
fn shortcut_row(row: &Shortcut, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    div()
        .id(element_id("proofread-shortcut", row.words))
        .role(Role::ListItem)
        .test_support()
        .aria_label(SharedString::from(row.label()))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_3()
        .gap_y_1()
        .min_h(at_base(28.))
        .py(at_base(3.))
        .text_sm()
        .child(div().min_w_0().child(row.words))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(row.keys.iter().map(|key| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(Kbd::new(key.stroke.clone()))
                        .children(
                            key.place
                                .map(|place| div().text_size(SMALL).text_color(muted).child(place)),
                        )
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    /// Bound by Proofread and in no row: the arrows, Home, End, Enter and Space
    /// of a list or a tree.
    const NOT_SHOWN: &[&str] = &[
        "proofread::SidebarPrevious",
        "proofread::SidebarNext",
        "proofread::SidebarFirst",
        "proofread::SidebarLast",
        "proofread::SidebarChoose",
        "proofread::SidebarExpand",
        "proofread::SidebarCollapse",
        "proofread::SelectPreviousCommit",
        "proofread::SelectNextCommit",
        "proofread::SelectFirstCommit",
        "proofread::SelectLastCommit",
        "proofread::ShowFirstFile",
        "proofread::ShowLastFile",
        "proofread::SelectPreviousGroup",
        "proofread::SelectNextGroup",
        "proofread::SelectFirstGroup",
        "proofread::SelectLastGroup",
        "proofread::PreviousFound",
        "proofread::NextFound",
        "proofread::FirstFound",
        "proofread::LastFound",
        "proofread::OpenFound",
        "proofread::OpenFoundGroup",
        "proofread::CloseFoundGroup",
    ];

    /// Keys of the kit that do something of Proofread's own in a text field.
    fn taken_from_the_kit() -> Vec<Box<dyn Action>> {
        let enter = |secondary, shift| Enter { secondary, shift };
        vec![
            Box::new(enter(false, false)),
            Box::new(enter(false, true)),
            Box::new(enter(true, false)),
            Box::new(Escape),
            Box::new(Paste),
            Box::new(IndentInline),
            Box::new(OutdentInline),
        ]
    }

    fn shown_actions() -> Vec<Box<dyn Action>> {
        PLACES
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .map(|entry| entry.said().expect("a registered command").1)
            .collect()
    }

    #[gpui_kit::test]
    fn every_key_of_proofread_has_a_row_or_a_reason_to_have_none(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let actions = shown_actions();
        for taken in taken_from_the_kit() {
            assert!(
                actions.iter().any(|shown| shown.partial_eq(taken.as_ref())),
                "on no row: {taken:?}"
            );
        }
        let shown: Vec<&str> = actions.iter().map(|action| action.name()).collect();
        let (bound, missing) = cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let own: Vec<&'static str> = keymap
                .bindings()
                .map(|binding| binding.action().name())
                // The rest are the kit's.
                .filter(|name| name.starts_with("proofread"))
                .collect();
            let missing: Vec<&str> = own
                .iter()
                .copied()
                .filter(|name| !shown.contains(name) && !NOT_SHOWN.contains(name))
                .collect();
            (own, missing)
        });
        assert!(bound.len() > 80, "only {} keys were looked at", bound.len());
        assert!(missing.is_empty(), "on no row: {missing:#?}");
        for left_out in NOT_SHOWN {
            assert!(!shown.contains(left_out), "{left_out} has a row");
            assert!(bound.contains(left_out), "{left_out} is not bound any more");
        }
    }

    #[gpui_kit::test]
    fn every_row_is_bound_and_is_there_once(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let seen = shown_actions();
        let rows = cx.update(|cx| {
            shortcuts(cx)
                .iter()
                .map(|(_, rows)| rows.len())
                .sum::<usize>()
        });
        assert_eq!(rows, seen.len(), "a row has no key");
        for (index, action) in seen.iter().enumerate() {
            let mut before = seen[..index].iter();
            let is_again = before.any(|other| other.partial_eq(action.as_ref()));
            assert!(!is_again, "{} has two rows", action.name());
        }
    }

    fn found(cx: &mut TestAppContext, query: &str) -> Vec<String> {
        cx.update(|cx| {
            matching(shortcuts(cx), query)
                .iter()
                .flat_map(|(_, rows)| rows.iter().map(Shortcut::label))
                .collect()
        })
    }

    #[gpui_kit::test]
    fn one_row_holds_every_key_of_an_action(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let key = proofread_keys::written;
        assert_eq!(
            found(cx, "next file")[0],
            format!("Next file: ], {} in the file list", key("Down"))
        );
        let zooms = ["Ctrl++", "Ctrl+=", "Ctrl+Shift++", "Ctrl+Shift+="].map(key);
        assert_eq!(
            found(cx, "zoom in"),
            [format!("Zoom in: {}", zooms.join(", "))]
        );
        assert_eq!(
            found(cx, "write a finding on the file"),
            [format!("Write a finding on the file: {}", key("Shift+C"))]
        );
    }

    #[gpui_kit::test]
    fn a_shortcut_is_found_by_its_words_its_key_and_its_place(cx: &mut TestAppContext) {
        cx.update(crate::init);
        assert_eq!(found(cx, "REVIEWED next").len(), 1, "in any order");
        assert_eq!(
            found(cx, "s"),
            ["Finish review: S"],
            "a key alone finds what it does, not every word with that letter"
        );
        let key = proofread_keys::written;
        let typed = |keys: &str| {
            if cfg!(target_os = "macos") {
                keys.replace("ctrl", "cmd").replace("Ctrl", "Cmd")
            } else {
                keys.to_owned()
            }
        };
        for keys in ["ctrl+b", "Ctrl-B"] {
            assert_eq!(
                found(cx, &typed(keys)),
                [
                    format!("Show or hide the repository sidebar: {}", key("Ctrl+B")),
                    format!("Bold: {}", key("Ctrl+B"))
                ],
                "{keys}"
            );
        }
        assert_eq!(
            found(cx, "list item"),
            [
                format!("A new line without a list item: {}", key("Shift+Enter")),
                format!("Indent the list item: {}", key("Tab")),
                format!("Outdent the list item: {}", key("Shift+Tab"))
            ]
        );
        assert_eq!(
            found(cx, &typed("ctrl+enter")),
            [format!(
                "Save the finding, or review the reply: {}",
                key("Ctrl+Enter")
            )]
        );
        assert!(found(cx, "escape").len() > 4);
        assert_eq!(found(cx, "finishing").len(), 6);
        assert!(found(cx, "teleport").is_empty());
    }

    #[test]
    fn a_key_typed_in_words_is_looked_for_as_macos_shows_it() {
        for (typed, shown) in [
            ("cmd+b", "⌘b"),
            ("cmd-shift-d", "⇧⌘d"),
            ("shift+command+enter", "⇧⌘⏎"),
            ("ctrl+alt+up", "⌃⌥↑"),
            ("next file", "next file"),
            ("tip-to-tip", "tip-to-tip"),
            ("s", "s"),
        ] {
            assert_eq!(typed_as_shown(typed, true), shown, "{typed}");
        }
        assert_eq!(typed_as_shown("ctrl-shift-b", false), "ctrl+shift+b");
    }
}
