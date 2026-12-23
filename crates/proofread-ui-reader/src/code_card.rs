//! What is known of a name, under its line.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{InteractiveElementExt as _, StyledExt as _};
use gpui_kit::component::diff::DiffFile;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, HighlightStyle,
    InteractiveElement as _, IntoElement as _, KeyDownEvent, ParentElement as _, Rems, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText,
    TestSupportExt as _, Window, div, prelude::FluentBuilder, relative, rems,
};
use proofread_ui_text::card;

use crate::names::{NameAsk, NamePick};
use crate::{CODE_CARD_KEY_CONTEXT, NextName, PreviousName, ShowDefinition, ShowUses};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeCard {
    pub pick: NamePick,
    pub state: CardState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardState {
    /// The reviewer has not let servers read this repository's code yet.
    AskToAllow {
        repository: String,
        server: String,
        /// The code is not on this computer: it is fetched first.
        downloads: bool,
    },
    /// With what is being done: `Indexing Rust… 40%`.
    Working(String),
    /// With whether asking again may help, and whether the settings may.
    Failed {
        problem: String,
        retry: bool,
        settings: bool,
    },
    /// The server knows of no definition.
    Nothing,
    Found {
        definitions: Vec<CardDefinition>,
        /// Which of them is shown, once one is.
        chosen: Option<usize>,
        /// What may be missing, a sentence each.
        notes: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardDefinition {
    /// The path in the repository, or the name of a dependency's file.
    pub path: String,
    pub line: usize,
    /// `a1b2c3d`, `base`, or nothing outside the repository.
    pub revision: Option<String>,
    pub is_changed_here: bool,
    pub first_line: usize,
    pub excerpt: Vec<String>,
}

pub type NameHandler = Rc<dyn Fn(NameAsk, &mut Window, &mut App)>;

/// Wider than a card of words, for lines of about a hundred characters.
const WIDTH: Rems = proofread_theme::at_base(800.);

const LIST_HEIGHT: Rems = proofread_theme::at_base(260.);

/// The most of a line that is laid out: a minified file is one line.
const LONGEST_LINE: usize = 400;

/// The most of a repository's name that is on a button.
const LONGEST_REPOSITORY: usize = 32;

const TAB: usize = 4;

/// What the card keeps while it is drawn. The rest is its owner's.
#[derive(Default)]
struct Held {
    /// The reviewer went back from one definition to the list of them.
    listed_again: bool,
    /// The row the keyboard is on.
    at: usize,
    list_scroll: ScrollHandle,
    code_scroll: ScrollHandle,
    excerpt: Option<(CardDefinition, Arc<HighlightTheme>, Rc<Vec<CodeLine>>)>,
}

type CodeLine = (SharedString, Vec<(Range<usize>, HighlightStyle)>);

/// The card. `focus` holds the keyboard while it is open: Enter then does what
/// the card is for, and Tab goes on to its buttons.
pub fn render(
    card: &CodeCard,
    focus: &FocusHandle,
    ask: &NameHandler,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let pick = &card.pick;
    let held = window.use_keyed_state(
        ElementId::Name(
            format!(
                "proofread-code-card-held/{}/{:?}/{}/{}",
                pick.path, pick.side, pick.line, pick.bytes.start
            )
            .into(),
        ),
        cx,
        |_, _| Held::default(),
    );
    let parts = Parts { card, ask, held };
    let default = parts.default_ask(cx);
    let has_list = parts.list(cx).is_some();
    let name = parts.name(cx);
    let frame = div()
        .id("proofread-code-card")
        .role(Role::Group)
        .test_support()
        .aria_label(name)
        .key_context(CODE_CARD_KEY_CONTEXT)
        .track_focus(focus);
    let frame = card::frame(frame, focus.contains_focused(window, cx), cx)
        .max_w(WIDTH)
        .focus_visible(|card| card.border_color(cx.theme().ring))
        .on_action({
            let (ask, pick) = (ask.clone(), pick.clone());
            move |_: &ShowUses, window, cx| ask(NameAsk::Uses(pick.clone()), window, cx)
        })
        .when(default == Some(NameAsk::GoTo), |frame| {
            let ask = ask.clone();
            frame.on_action(move |_: &ShowDefinition, window, cx| ask(NameAsk::GoTo, window, cx))
        })
        .when(has_list, |frame| {
            let (previous, next) = (parts.step(false, cx), parts.step(true, cx));
            frame
                .on_action(move |_: &PreviousName, _, cx| previous(cx))
                .on_action(move |_: &NextName, _, cx| next(cx))
        })
        .when_some(default, |frame, default| {
            let (ask, focus) = (ask.clone(), focus.clone());
            // On a button of the card, Enter presses that button. A held Enter
            // is still the one that chose the name.
            frame.on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "enter"
                    && !key.modifiers.modified()
                    && !event.is_held
                    && focus.is_focused(window)
                {
                    cx.stop_propagation();
                    ask(default.clone(), window, cx);
                }
            })
        });
    card::ground_in_diff(cx)
        .child(parts.fill(frame, cx))
        .into_any_element()
}

/// What every part of one card is drawn from.
struct Parts<'a> {
    card: &'a CodeCard,
    ask: &'a NameHandler,
    held: Entity<Held>,
}

impl Parts<'_> {
    /// The definitions to choose from, when none is on show.
    fn list(&self, cx: &App) -> Option<&[CardDefinition]> {
        match &self.card.state {
            CardState::Found { definitions, .. }
                if definitions.len() > 1 && self.shown(cx).is_none() =>
            {
                Some(definitions)
            }
            _ => None,
        }
    }

    fn shown(&self, cx: &App) -> Option<&CardDefinition> {
        let CardState::Found {
            definitions,
            chosen,
            ..
        } = &self.card.state
        else {
            return None;
        };
        if let [only] = definitions.as_slice() {
            return Some(only);
        }
        let chosen = chosen.filter(|_| !self.held.read(cx).listed_again)?;
        definitions.get(chosen)
    }

    /// The row the keyboard is on, of a list that may have become shorter.
    fn row(&self, cx: &App) -> usize {
        let last = self.list(cx).map_or(0, |list| list.len() - 1);
        self.held.read(cx).at.min(last)
    }

    fn default_ask(&self, cx: &App) -> Option<NameAsk> {
        match &self.card.state {
            CardState::AskToAllow { .. } => Some(NameAsk::Allow),
            CardState::Working(_) => None,
            CardState::Failed { retry: true, .. } => Some(NameAsk::Retry),
            CardState::Failed { settings: true, .. } => Some(NameAsk::OpenSettings),
            CardState::Failed { .. } | CardState::Nothing => Some(NameAsk::CloseCard),
            CardState::Found { .. } if self.shown(cx).is_some() => Some(NameAsk::GoTo),
            CardState::Found { .. } if self.list(cx).is_some() => {
                Some(NameAsk::Choose(self.row(cx)))
            }
            CardState::Found { .. } => Some(NameAsk::CloseCard),
        }
    }

    fn name(&self, cx: &App) -> String {
        let name = &self.card.pick.name;
        match &self.card.state {
            CardState::AskToAllow { server, .. } => format!("Let {server} read this code?"),
            CardState::Working(words) => format!("Looking up {name}: {words}"),
            CardState::Failed { .. } => format!("Could not look up {name}"),
            CardState::Nothing => nothing(name),
            CardState::Found { .. } => match (self.shown(cx), self.list(cx)) {
                (Some(shown), _) => format!("Definition of {name}: {}", place(shown)),
                (None, Some(list)) => format!("{} definitions of {name}", list.len()),
                (None, None) => nothing(name),
            },
        }
    }

    fn step(&self, forward: bool, cx: &App) -> impl Fn(&mut App) + use<> {
        let (held, at) = (self.held.clone(), self.row(cx));
        let last = self.list(cx).map_or(0, |list| list.len() - 1);
        move |cx| {
            held.update(cx, |held, cx| {
                held.at = if forward {
                    (at + 1).min(last)
                } else {
                    at.saturating_sub(1)
                };
                held.list_scroll.scroll_to_item(held.at);
                cx.notify();
            });
        }
    }

    fn on(&self, what: NameAsk) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let ask = self.ask.clone();
        move |_, window, cx| ask(what.clone(), window, cx)
    }

    fn fill<E: gpui_kit::ParentElement + FluentBuilder>(&self, frame: E, cx: &mut App) -> E {
        let name = &self.card.pick.name;
        match &self.card.state {
            CardState::AskToAllow {
                repository,
                server,
                downloads,
            } => {
                let words = if *downloads {
                    format!(
                        "To answer, Proofread downloads this code, and {server} reads the copy \
                         on this computer, in a sandbox. You can take this back in Settings."
                    )
                } else {
                    format!(
                        "To answer, {server} reads a copy of this code on this computer, in a \
                         sandbox where there is one. You can take this back in Settings."
                    )
                };
                frame.child(self.heading(self.name(cx), cx)).child(
                    card::part(true, cx)
                        .child(said("proofread-code-card-words", Role::Label, words))
                        .child(
                            actions()
                                .child(
                                    Button::new("proofread-code-card-allow")
                                        .small()
                                        .primary()
                                        .label(format!("Allow for {}", shortened(repository)))
                                        .accessibility_label(format!("Allow for {repository}"))
                                        .on_click(self.on(NameAsk::Allow)),
                                )
                                .child(
                                    self.close_button()
                                        .outline()
                                        .label("Not now")
                                        .accessibility_label("Not now"),
                                ),
                        ),
                )
            }
            CardState::Working(words) => frame.child(self.line(
                Some(Spinner::new().xsmall().into_any_element()),
                words.clone(),
                cx,
            )),
            CardState::Failed {
                problem,
                retry,
                settings,
            } => frame.child(self.heading(self.name(cx), cx)).child(
                card::part(true, cx)
                    .child(said(
                        "proofread-code-card-problem",
                        Role::Alert,
                        problem.clone(),
                    ))
                    .child(
                        actions()
                            .when(*retry, |row| {
                                row.child(
                                    Button::new("proofread-code-card-retry")
                                        .small()
                                        .outline()
                                        .label("Try again")
                                        .on_click(self.on(NameAsk::Retry)),
                                )
                            })
                            .when(*settings, |row| {
                                row.child(
                                    Button::new("proofread-code-card-settings")
                                        .small()
                                        .outline()
                                        .label("Settings\u{2026}")
                                        .on_click(self.on(NameAsk::OpenSettings)),
                                )
                            })
                            .child(self.close_button()),
                    ),
            ),
            CardState::Nothing => frame.child(self.line(None, nothing(name), cx)),
            CardState::Found { notes, .. } => {
                if let Some(shown) = self.shown(cx) {
                    let code = self.code(shown, cx);
                    let has_code = !shown.excerpt.is_empty();
                    frame
                        .child(self.definition_heading(shown, cx))
                        .when(has_code, |frame| frame.child(code))
                        .child(
                            card::part(!has_code, cx)
                                .child(self.definition_actions(cx))
                                .children(notes_of(notes, cx)),
                        )
                } else if let Some(list) = self.list(cx) {
                    frame
                        .child(self.heading(self.name(cx), cx))
                        .child(self.rows(list, cx))
                        .child(
                            card::part(false, cx)
                                .child(
                                    actions()
                                        .child(self.uses_button(cx))
                                        .child(self.close_button()),
                                )
                                .children(notes_of(notes, cx)),
                        )
                } else {
                    frame.child(self.heading(nothing(name), cx)).child(
                        card::part(true, cx)
                            .children(notes_of(notes, cx))
                            .child(actions().child(self.close_button())),
                    )
                }
            }
        }
    }

    fn heading(&self, words: String, cx: &App) -> Div {
        card::band(div(), proofread_theme::look(cx).panel, false, cx).child(
            div()
                .id("proofread-code-card-heading")
                .role(Role::Label)
                .test_support()
                .aria_label(words.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(words),
        )
    }

    /// The whole card on one line, with the way out of it.
    fn line(&self, before: Option<AnyElement>, words: String, cx: &App) -> Div {
        card::band(div(), proofread_theme::look(cx).panel, true, cx)
            .children(before)
            .child(
                div()
                    .id("proofread-code-card-status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(words),
            )
            .child(self.close_button())
    }

    fn close_button(&self) -> Button {
        Button::new("proofread-code-card-close")
            .small()
            .ghost()
            .label("Close")
            .accessibility_label("Close what is known of this name")
            .on_click(self.on(NameAsk::CloseCard))
    }

    fn uses_button(&self, cx: &App) -> Button {
        Button::new("proofread-code-card-uses")
            .small()
            .outline()
            .label("Show uses")
            .when_some(proofread_keys::key_cap(&ShowUses, cx), |button, key| {
                button.child(div().ml_1().child(key))
            })
            .on_click(self.on(NameAsk::Uses(self.card.pick.clone())))
    }

    fn definition_heading(&self, shown: &CardDefinition, cx: &App) -> Div {
        card::band(div(), proofread_theme::look(cx).panel, false, cx)
            .child(path_words("proofread-code-card-path", shown))
            .children(aside(shown).map(|words| {
                quiet(words, cx)
                    .id("proofread-code-card-aside")
                    .test_support()
            }))
    }

    fn definition_actions(&self, cx: &App) -> Div {
        let several = match &self.card.state {
            CardState::Found { definitions, .. } if definitions.len() > 1 => definitions.len(),
            _ => 0,
        };
        actions()
            .child(
                Button::new("proofread-code-card-go")
                    .small()
                    .outline()
                    .label("Go to definition")
                    .when_some(
                        proofread_keys::key_cap(&ShowDefinition, cx),
                        |button, key| button.child(div().ml_1().child(key)),
                    )
                    .on_click(self.on(NameAsk::GoTo)),
            )
            .child(self.uses_button(cx))
            .when(several > 0, |row| {
                let held = self.held.clone();
                row.child(
                    Button::new("proofread-code-card-list-again")
                        .small()
                        .ghost()
                        .label(format!("All {several} definitions"))
                        .accessibility_label("Back to the list of definitions")
                        .on_click(move |_, _, cx| {
                            held.update(cx, |held, cx| {
                                held.listed_again = true;
                                cx.notify();
                            });
                        }),
                )
            })
            .child(self.close_button())
    }

    fn rows(&self, list: &[CardDefinition], cx: &App) -> AnyElement {
        let theme = cx.theme();
        let row = self.row(cx);
        let held = self.held.read(cx);
        let rows = div()
            .id("proofread-code-card-list")
            .role(Role::ListBox)
            .test_support()
            .aria_label("Definitions")
            .max_h(LIST_HEIGHT)
            .overflow_y_scroll()
            .track_scroll(&held.list_scroll)
            .flex()
            .flex_col()
            .py_1()
            .children(list.iter().enumerate().map(|(index, definition)| {
                let (held, choose) = (self.held.clone(), self.on(NameAsk::Choose(index)));
                let is_on = index == row;
                let words = match aside(definition) {
                    Some(aside) => format!("{}, {aside}", place(definition)),
                    None => place(definition),
                };
                div()
                    .id(("proofread-code-card-definition", index))
                    .role(Role::ListBoxOption)
                    .test_support()
                    .aria_label(words)
                    .aria_selected(is_on)
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .px(proofread_theme::INSET)
                    .py_1()
                    .map(|row| {
                        if is_on {
                            row.bg(theme.list_active)
                        } else {
                            row.hover(|row| row.bg(theme.list_hover))
                        }
                    })
                    .on_click(move |event: &ClickEvent, window, cx| {
                        held.update(cx, |held, cx| {
                            held.at = index;
                            held.listed_again = false;
                            cx.notify();
                        });
                        choose(event, window, cx);
                    })
                    .child(path_words(
                        ("proofread-code-card-definition-path", index),
                        definition,
                    ))
                    .children(aside(definition).map(|words| quiet(words, cx)))
            }));
        div()
            .relative()
            .min_w_0()
            .child(rows)
            .vertical_scrollbar(&held.list_scroll)
            .into_any_element()
    }

    fn code(&self, shown: &CardDefinition, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let mark = proofread_theme::look(cx).range_fill;
        let lines = self.held.update(cx, |held, _| match &held.excerpt {
            Some((of, colours, lines))
                if of == shown && Arc::ptr_eq(colours, &theme.highlight_theme) =>
            {
                lines.clone()
            }
            _ => {
                let lines = Rc::new(coloured(shown, &theme));
                held.excerpt = Some((shown.clone(), theme.highlight_theme.clone(), lines.clone()));
                lines
            }
        });
        let scroll = self.held.read(cx).code_scroll.clone();
        let marked = shown.line.checked_sub(shown.first_line);
        let numbers = div()
            .flex()
            .flex_col()
            .flex_none()
            .text_right()
            .text_color(theme.muted_foreground)
            .children((0..lines.len()).map(|index| {
                div()
                    .pl(proofread_theme::INSET)
                    .pr_2()
                    .when(marked == Some(index), |line| line.bg(mark))
                    .child((shown.first_line + index).to_string())
            }));
        let code = div()
            .id("proofread-code-card-lines")
            .overflow_x_scroll()
            // Otherwise the wheel over the code does not move the diff.
            .lock_scroll_axis()
            .test_support()
            .flex()
            .flex_1()
            .min_w_0()
            .track_scroll(&scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .min_w_full()
                    .whitespace_nowrap()
                    .children(lines.iter().enumerate().map(|(index, (text, colours))| {
                        div()
                            .id(("proofread-code-card-line", shown.first_line + index))
                            .test_support()
                            .pr(proofread_theme::INSET)
                            .when(marked == Some(index), |line| line.bg(mark))
                            .child(StyledText::new(text.clone()).with_highlights(colours.clone()))
                    })),
            );
        div()
            .id("proofread-code-card-code")
            .role(Role::Label)
            .test_support()
            .aria_label(shown.excerpt.join("\n"))
            .relative()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .py_1()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(rems(theme.mono_font_size.as_f32() / 16.))
                    .line_height(relative(LINE))
                    .child(numbers)
                    .child(code),
            )
            .horizontal_scrollbar(&scroll)
            .into_any_element()
    }
}

/// As high as the Kit makes a line of code in the diff.
const LINE: f32 = 1.6;

fn nothing(name: &str) -> String {
    format!("No definition found for {name}.")
}

fn place(definition: &CardDefinition) -> String {
    format!("{}:{}", definition.path, definition.line)
}

fn aside(definition: &CardDefinition) -> Option<String> {
    let revision = definition.revision.as_ref().map(|at| format!("at {at}"));
    let changed = definition
        .is_changed_here
        .then(|| "Changed in this review".to_owned());
    let words: Vec<String> = revision.into_iter().chain(changed).collect();
    (!words.is_empty()).then(|| words.join(" · "))
}

fn actions() -> Div {
    div().flex().flex_wrap().items_center().gap_2().min_w_0()
}

fn said(id: &'static str, role: Role, words: String) -> AnyElement {
    div()
        .id(id)
        .role(role)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .whitespace_normal()
        .child(words)
        .into_any_element()
}

fn quiet(words: String, cx: &App) -> Div {
    div()
        .min_w_0()
        .flex_shrink(1.)
        .truncate()
        .text_size(proofread_theme::SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(words)
}

/// The end of a path says more than its start.
fn path_words(id: impl Into<ElementId>, definition: &CardDefinition) -> AnyElement {
    let words = place(definition);
    let full = words.clone();
    div()
        .id(id)
        .role(Role::Label)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .flex_shrink(1.)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .font_medium()
        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
        .child(words)
        .into_any_element()
}

fn notes_of(notes: &[String], cx: &App) -> Vec<AnyElement> {
    notes
        .iter()
        .enumerate()
        .map(|(index, note)| {
            div()
                .id(("proofread-code-card-note", index))
                .role(Role::Label)
                .test_support()
                .aria_label(note.clone())
                .min_w_0()
                .whitespace_normal()
                .text_size(proofread_theme::SMALL)
                .text_color(cx.theme().muted_foreground)
                .child(note.clone())
                .into_any_element()
        })
        .collect()
}

fn shortened(repository: &str) -> String {
    cut(repository, LONGEST_REPOSITORY)
}

fn cut(text: &str, longest: usize) -> String {
    match text.char_indices().nth(longest) {
        Some((end, _)) => format!("{}\u{2026}", &text[..end]),
        None => text.to_owned(),
    }
}

fn with_spaces(line: &str) -> String {
    let mut spaced = String::with_capacity(line.len());
    let mut column = 0;
    for character in line.chars() {
        if character == '\t' {
            let width = TAB - column % TAB;
            spaced.extend(std::iter::repeat_n(' ', width));
            column += width;
        } else {
            spaced.push(character);
            column += 1;
        }
    }
    spaced
}

/// The lines as they are drawn, each with its colours.
fn coloured(shown: &CardDefinition, theme: &gpui_kit::component::Theme) -> Vec<CodeLine> {
    let lines: Vec<String> = shown
        .excerpt
        .iter()
        .map(|line| with_spaces(&cut(line.trim_end_matches(['\r', '\n']), LONGEST_LINE)))
        .collect();
    let language = DiffFile::unchanged(shown.path.clone(), "").language();
    let colours = crate::syntax::code_styles(&language, &lines.join("\n"), theme);
    let mut start = 0;
    lines
        .into_iter()
        .map(|line| {
            let (from, to) = (start, start + line.len());
            start = to + 1;
            let here = colours
                .iter()
                .filter(|(range, _)| range.start < to && range.end > from)
                .map(|(range, style)| {
                    (
                        range.start.max(from) - from..range.end.min(to) - from,
                        *style,
                    )
                })
                .collect();
            (line.into(), here)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, IntoElement, KeyBinding, Render, TestAppContext, VisualTestContext, px,
    };
    use proofread_comparison::Side;

    use super::*;

    struct Host {
        card: CodeCard,
        focus: FocusHandle,
        asked: Rc<RefCell<Vec<NameAsk>>>,
        width: f32,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let asked = self.asked.clone();
            let ask: NameHandler = Rc::new(move |ask, _, _| asked.borrow_mut().push(ask));
            div()
                .id("around")
                .test_support()
                .w(px(self.width)) // house-lint: allow raw-px a test's own width
                .child(render(&self.card, &self.focus, &ask, window, cx))
        }
    }

    struct Stage<'a> {
        host: Entity<Host>,
        cx: &'a mut VisualTestContext,
    }

    fn pick() -> NamePick {
        NamePick {
            path: "src/lib.rs".to_owned(),
            side: Side::Modified,
            line: 12,
            bytes: 4..8,
            name: "load".to_owned(),
        }
    }

    fn stage(state: CardState, width: f32, cx: &mut TestAppContext) -> Stage<'_> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            proofread_theme::install(cx);
            cx.bind_keys([
                KeyBinding::new("up", PreviousName, Some(CODE_CARD_KEY_CONTEXT)),
                KeyBinding::new("down", NextName, Some(CODE_CARD_KEY_CONTEXT)),
                KeyBinding::new("d", ShowDefinition, Some(CODE_CARD_KEY_CONTEXT)),
                KeyBinding::new("shift-d", ShowUses, Some(CODE_CARD_KEY_CONTEXT)),
            ]);
        });
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            card: CodeCard {
                pick: pick(),
                state,
            },
            focus: cx.focus_handle().tab_stop(true),
            asked: Rc::default(),
            width,
        });
        let mut stage = Stage { host, cx };
        stage.draw();
        let focus = stage.host.read_with(stage.cx, |host, _| host.focus.clone());
        stage.cx.update(|window, cx| focus.focus(window, cx));
        stage.draw();
        stage
    }

    impl Stage<'_> {
        fn draw(&mut self) {
            for _ in 0..2 {
                self.cx.run_until_parked();
                self.cx.update(|window, cx| window.render_frame(cx));
            }
        }

        fn press(&mut self, key: &str) {
            self.cx.update(|window, cx| window.press(key, cx));
            self.draw();
        }

        fn click(&mut self, id: impl Into<ElementId>) {
            let id = id.into();
            self.cx.update(|window, cx| window.click(id, cx));
            self.draw();
        }

        fn label(&mut self, id: impl Into<ElementId>) -> Option<String> {
            let id = id.into();
            self.cx.update(|window, _| {
                window
                    .try_find(id)
                    .and_then(|found| found.label().map(str::to_owned))
            })
        }

        fn width(&mut self, id: impl Into<ElementId>) -> f32 {
            let id = id.into();
            self.cx
                .update(|window, _| window.find(id).bounds().size.width.into())
        }

        fn asked(&mut self) -> Vec<NameAsk> {
            self.host.read_with(self.cx, |host, _| {
                std::mem::take(&mut *host.asked.borrow_mut())
            })
        }

        fn show(&mut self, state: CardState) {
            self.host.update(self.cx, |host, cx| {
                host.card.state = state;
                cx.notify();
            });
            self.draw();
        }
    }

    fn definition(path: &str, line: usize) -> CardDefinition {
        CardDefinition {
            path: path.to_owned(),
            line,
            revision: Some("a1b2c3d".to_owned()),
            is_changed_here: true,
            first_line: line - 1,
            excerpt: vec![
                "/// Reads it.".to_owned(),
                "pub fn load(path: &Path) {".to_owned(),
                "\tread(path)".to_owned(),
                "}".to_owned(),
            ],
        }
    }

    fn found(definitions: Vec<CardDefinition>, chosen: Option<usize>) -> CardState {
        CardState::Found {
            definitions,
            chosen,
            notes: vec!["Code made by build scripts is left out.".to_owned()],
        }
    }

    #[gpui_kit::test]
    fn enter_allows_and_not_now_closes(cx: &mut TestAppContext) {
        let ask = CardState::AskToAllow {
            repository: "proofread".to_owned(),
            server: "rust-analyzer".to_owned(),
            downloads: false,
        };
        let mut stage = stage(ask, 600., cx);
        let words = stage.label("proofread-code-card-words").unwrap();
        for said in ["rust-analyzer", "on this computer", "sandbox", "Settings"] {
            assert!(words.contains(said), "{words}");
        }
        assert_eq!(
            stage.label("proofread-code-card-allow").as_deref(),
            Some("Allow for proofread")
        );
        stage.press("enter");
        assert_eq!(stage.asked(), [NameAsk::Allow]);
        stage.click("proofread-code-card-close");
        assert_eq!(stage.asked(), [NameAsk::CloseCard]);
        stage.click("proofread-code-card-allow");
        assert_eq!(stage.asked(), [NameAsk::Allow]);
    }

    #[gpui_kit::test]
    fn tab_goes_from_the_card_to_its_buttons_and_enter_presses_the_one_it_is_on(
        cx: &mut TestAppContext,
    ) {
        let mut stage = stage(found(vec![definition("src/load.rs", 40)], None), 600., cx);
        let tab = |stage: &mut Stage<'_>| {
            stage.cx.update(|window, cx| window.focus_next(cx));
            stage.draw();
        };
        tab(&mut stage);
        tab(&mut stage);
        stage.press("enter");
        assert_eq!(stage.asked(), [NameAsk::Uses(pick())]);
        tab(&mut stage);
        stage.press("enter");
        assert_eq!(stage.asked(), [NameAsk::CloseCard]);
    }

    #[gpui_kit::test]
    fn work_is_said_and_enter_does_nothing_to_it(cx: &mut TestAppContext) {
        let mut stage = stage(
            CardState::Working("Indexing Rust… 40%".to_owned()),
            600.,
            cx,
        );
        assert_eq!(
            stage.label("proofread-code-card-status").as_deref(),
            Some("Indexing Rust… 40%")
        );
        stage.press("enter");
        assert_eq!(stage.asked(), []);
        stage.click("proofread-code-card-close");
        assert_eq!(stage.asked(), [NameAsk::CloseCard]);
    }

    #[gpui_kit::test]
    fn a_failure_offers_only_what_may_help(cx: &mut TestAppContext) {
        let failed = |retry, settings| CardState::Failed {
            problem: "rust-analyzer was not found.".to_owned(),
            retry,
            settings,
        };
        let mut stage = stage(failed(true, false), 600., cx);
        assert_eq!(
            stage.label("proofread-code-card-problem").as_deref(),
            Some("rust-analyzer was not found.")
        );
        assert_eq!(stage.label("proofread-code-card-settings"), None);
        stage.press("enter");
        stage.show(failed(false, true));
        assert_eq!(stage.label("proofread-code-card-retry"), None);
        stage.press("enter");
        stage.show(failed(false, false));
        stage.press("enter");
        assert_eq!(
            stage.asked(),
            [NameAsk::Retry, NameAsk::OpenSettings, NameAsk::CloseCard]
        );
    }

    #[gpui_kit::test]
    fn a_name_without_a_definition_says_so(cx: &mut TestAppContext) {
        let mut stage = stage(CardState::Nothing, 600., cx);
        assert_eq!(
            stage.label("proofread-code-card-status").as_deref(),
            Some("No definition found for load.")
        );
        stage.show(found(Vec::new(), None));
        assert_eq!(
            stage.label("proofread-code-card-heading").as_deref(),
            Some("No definition found for load.")
        );
        stage.press("enter");
        assert_eq!(stage.asked(), [NameAsk::CloseCard]);
    }

    #[gpui_kit::test]
    fn the_only_definition_is_shown_and_its_keys_go_there_and_to_the_uses(cx: &mut TestAppContext) {
        let mut stage = stage(found(vec![definition("src/load.rs", 40)], None), 600., cx);
        assert_eq!(
            stage.label("proofread-code-card").as_deref(),
            Some("Definition of load: src/load.rs:40")
        );
        assert!(
            stage
                .label("proofread-code-card-code")
                .is_some_and(|code| code.contains("pub fn load"))
        );
        assert_eq!(
            stage
                .label(("proofread-code-card-note", 0_usize))
                .as_deref(),
            Some("Code made by build scripts is left out.")
        );
        stage.press("enter");
        stage.press("d");
        stage.press("shift-d");
        assert_eq!(
            stage.asked(),
            [NameAsk::GoTo, NameAsk::GoTo, NameAsk::Uses(pick())]
        );
    }

    #[gpui_kit::test]
    fn one_of_several_is_chosen_by_the_reviewer_who_can_go_back_to_the_list(
        cx: &mut TestAppContext,
    ) {
        let several = vec![
            definition("src/a.rs", 4),
            definition("src/b.rs", 8),
            definition("src/c.rs", 15),
        ];
        let mut stage = stage(found(several.clone(), None), 600., cx);
        assert_eq!(
            stage.label("proofread-code-card-heading").as_deref(),
            Some("3 definitions of load")
        );
        assert_eq!(stage.label("proofread-code-card-code"), None);
        stage.press("up");
        stage.press("down");
        stage.press("enter");
        assert_eq!(stage.asked(), [NameAsk::Choose(1)]);
        stage.show(found(several.clone(), Some(1)));
        assert_eq!(
            stage.label("proofread-code-card").as_deref(),
            Some("Definition of load: src/b.rs:8")
        );
        stage.click("proofread-code-card-list-again");
        assert_eq!(stage.label("proofread-code-card-go"), None);
        stage.click(("proofread-code-card-definition", 1_usize));
        assert_eq!(stage.asked(), [NameAsk::Choose(1)]);
        assert!(
            stage.label("proofread-code-card-go").is_some(),
            "choosing the same one again shows it"
        );
    }

    #[gpui_kit::test]
    fn long_paths_lines_and_names_do_not_widen_the_card(cx: &mut TestAppContext) {
        let mut long = definition(&format!("{}/lib.rs", "folder/".repeat(60)), 1_000_000);
        long.excerpt[1] = "x + ".repeat(5_000);
        long.revision = Some("a".repeat(200));
        let mut stage = stage(found(vec![long.clone()], None), 420., cx);
        let within = |stage: &mut Stage<'_>, state: &str| {
            assert_eq!(stage.width("around"), 420., "{state}");
            let card = stage.width("proofread-code-card");
            assert!(card <= 420., "{state}: {card}");
            for id in [
                "proofread-code-card-path",
                "proofread-code-card-aside",
                "proofread-code-card-lines",
                "proofread-code-card-heading",
                "proofread-code-card-status",
                "proofread-code-card-allow",
            ] {
                let bounds = stage.cx.update(|window, _| {
                    let card = window.find("proofread-code-card").bounds();
                    let part = window.try_find(id)?.bounds();
                    Some((card, part))
                });
                if let Some((card, part)) = bounds {
                    assert!(part.right() <= card.right(), "{state}: {id}");
                    assert!(part.left() >= card.left(), "{state}: {id}");
                }
            }
        };
        within(&mut stage, "one definition");
        assert!(stage.width("proofread-code-card-path") > 40.);
        stage.show(found(vec![long.clone(), long], None));
        within(&mut stage, "a list");
        stage.show(CardState::AskToAllow {
            repository: "r".repeat(300),
            server: "s".repeat(300),
            downloads: true,
        });
        within(&mut stage, "asking");
        stage.show(CardState::Working("w ".repeat(400)));
        within(&mut stage, "working");
    }

    #[gpui_kit::test]
    fn the_code_is_coloured_once_and_again_for_another_theme(cx: &mut TestAppContext) {
        let shown = definition("src/load.rs", 40);
        cx.update(|cx| {
            gpui_kit::init(cx);
            proofread_theme::install(cx);
            let lines = coloured(&shown, cx.theme());
            let texts: Vec<&str> = lines.iter().map(|(text, _)| text.as_ref()).collect();
            assert_eq!(
                texts,
                [
                    "/// Reads it.",
                    "pub fn load(path: &Path) {",
                    "    read(path)",
                    "}"
                ]
            );
            for (text, colours) in &lines {
                assert!(
                    colours
                        .iter()
                        .all(|(range, _)| text.get(range.clone()).is_some())
                );
            }
            let (_, keyword) = &lines[1].1[0];
            assert_eq!(
                keyword.color,
                cx.theme()
                    .highlight_theme
                    .style("keyword")
                    .and_then(|style| style.color)
            );
        });
    }

    #[test]
    fn tabs_are_spaces_to_the_next_stop_and_a_very_long_line_is_cut() {
        assert_eq!(with_spaces("\tab\tc"), "    ab  c");
        assert_eq!(cut("naïve", 3), "naï…");
        assert_eq!(cut("naïve", 5), "naïve");
    }
}
