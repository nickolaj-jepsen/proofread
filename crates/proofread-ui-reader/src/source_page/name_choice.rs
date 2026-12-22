//! Which name of the page is meant: the one under the pointer, the one at hand
//! or the one being chosen with the keyboard. The diff of a review means names
//! the same way (see `detail/names.rs`).

use std::ops::Range;

use gpui_kit::component::Theme;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide, DiffSpanHighlight};
use gpui_kit::transparent_black;
use proofread_comparison::Side;

use crate::names::{NameAsk, NamePick, name_at, names_in};

/// A line with names on it. A page shows one version of a file, as the new side.
#[derive(Clone, Copy, Debug)]
pub(super) struct NamedLine<'a> {
    pub path: &'a str,
    pub line: usize,
    pub text: &'a str,
}

#[derive(Debug)]
struct Choosing {
    names: Vec<NamePick>,
    at: usize,
    uses: bool,
}

#[derive(Debug, Default)]
pub(super) struct NameChoice {
    hovered: Option<NamePick>,
    /// The one clicked or asked about last, until the reviewer is at another
    /// line.
    at_hand: Option<NamePick>,
    choosing: Option<Choosing>,
}

impl NamedLine<'_> {
    fn pick(&self, bytes: Range<usize>) -> Option<NamePick> {
        Some(NamePick {
            path: self.path.to_owned(),
            side: Side::Modified,
            line: self.line,
            name: self.text.get(bytes.clone())?.to_owned(),
            bytes,
        })
    }

    /// The name this byte is part of. A pointer is on the byte, not after it.
    pub(super) fn name_under(&self, offset: usize) -> Option<NamePick> {
        let bytes = name_at(self.text, offset).filter(|bytes| bytes.contains(&offset))?;
        self.pick(bytes)
    }
}

fn ask(name: NamePick, uses: bool) -> NameAsk {
    if uses {
        NameAsk::Uses(name)
    } else {
        NameAsk::Definition(name)
    }
}

impl NameChoice {
    /// Returns whether what is drawn changed.
    pub(super) fn hover(&mut self, name: Option<NamePick>) -> bool {
        let changed = self.hovered != name;
        self.hovered = name;
        changed
    }

    pub(super) fn hovered(&self) -> Option<&NamePick> {
        self.hovered.as_ref()
    }

    pub(super) fn click(&mut self, name: Option<NamePick>) {
        self.choosing = None;
        self.at_hand = name;
    }

    /// What a key asks: about the name being chosen or the one at hand.
    pub(super) fn ask(&mut self, uses: bool) -> Option<NameAsk> {
        if let Some(choosing) = &mut self.choosing {
            choosing.uses = uses;
            return self.choose();
        }
        self.at_hand.clone().map(|name| ask(name, uses))
    }

    /// Lets the reviewer choose among the names of a line, if it has any.
    pub(super) fn start(&mut self, line: NamedLine<'_>, uses: bool) -> bool {
        let names: Vec<NamePick> = names_in(line.text)
            .into_iter()
            .filter_map(|bytes| line.pick(bytes))
            .collect();
        self.choosing = (!names.is_empty()).then_some(Choosing { names, at: 0, uses });
        self.choosing.is_some()
    }

    pub(super) fn is_choosing(&self) -> bool {
        self.choosing.is_some()
    }

    /// The name the keyboard is on, and where it is among those of the line.
    pub(super) fn chosen(&self) -> Option<(&NamePick, usize, usize)> {
        let Choosing { names, at, .. } = self.choosing.as_ref()?;
        Some((&names[*at], at + 1, names.len()))
    }

    pub(super) fn step(&mut self, forward: bool) {
        if let Some(Choosing { names, at, .. }) = &mut self.choosing {
            *at = if forward {
                (*at + 1).min(names.len() - 1)
            } else {
                at.saturating_sub(1)
            };
        }
    }

    /// Ends the choosing with the name it is on.
    pub(super) fn choose(&mut self) -> Option<NameAsk> {
        let mut choosing = self.choosing.take()?;
        let name = choosing.names.swap_remove(choosing.at);
        self.at_hand = Some(name.clone());
        Some(ask(name, choosing.uses))
    }

    /// Ends the choosing without a name. Returns whether there was any.
    pub(super) fn leave(&mut self) -> bool {
        self.choosing.take().is_some()
    }

    /// The reviewer is at this line now, or at none.
    pub(super) fn leave_line_for(&mut self, line: Option<usize>) {
        self.choosing = None;
        self.at_hand.take_if(|name| line != Some(name.line));
    }

    /// `is_link` is whether the key that makes the name under the pointer a
    /// link is down.
    pub(super) fn highlights(&self, is_link: bool, theme: &Theme) -> Vec<DiffSpanHighlight> {
        let chosen = self.chosen().map(|(name, ..)| {
            span(name)
                .with_background(theme.ring.opacity(0.4))
                .with_underline()
        });
        let hovered = self.hovered.as_ref().filter(|_| is_link).map(|name| {
            span(name)
                .with_background(transparent_black())
                .with_foreground(theme.link)
                .with_underline()
        });
        chosen.into_iter().chain(hovered).collect()
    }
}

fn span(name: &NamePick) -> DiffSpanHighlight {
    DiffSpanHighlight::new(
        DiffLinePosition::new(name.path.clone(), DiffSide::Modified, name.line),
        name.bytes.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "let total = sum(first, second);";

    fn line(line: usize) -> NamedLine<'static> {
        NamedLine {
            path: "src/lib.rs",
            line,
            text: TEXT,
        }
    }

    fn name(at: usize, word: &str) -> NamePick {
        line(at).name_under(TEXT.find(word).unwrap()).unwrap()
    }

    #[test]
    fn a_pointer_just_after_a_name_is_not_on_it() {
        let after = TEXT.find("sum").unwrap() + 3;
        assert_eq!(line(4).name_under(after), None);
        assert_eq!(
            line(4).name_under(after - 1).map(|name| name.name),
            Some("sum".to_owned())
        );
    }

    #[test]
    fn a_key_asks_about_the_name_clicked_until_the_reviewer_is_at_another_line() {
        let mut choice = NameChoice::default();
        assert_eq!(choice.ask(false), None);
        choice.click(Some(name(4, "second")));
        choice.leave_line_for(Some(4));
        assert_eq!(choice.ask(true), Some(NameAsk::Uses(name(4, "second"))));
        choice.leave_line_for(Some(5));
        assert_eq!(choice.ask(true), None);
    }

    #[test]
    fn names_are_stepped_through_to_the_ends_and_the_chosen_one_is_asked_about() {
        let mut choice = NameChoice::default();
        assert!(choice.start(line(4), true));
        assert_eq!(choice.chosen(), Some((&name(4, "total"), 1, 4)));
        choice.step(false);
        assert_eq!(choice.chosen(), Some((&name(4, "total"), 1, 4)));
        for _ in 0..9 {
            choice.step(true);
        }
        assert_eq!(choice.chosen(), Some((&name(4, "second"), 4, 4)));
        assert_eq!(choice.choose(), Some(NameAsk::Uses(name(4, "second"))));
        assert!(!choice.is_choosing());
        assert_eq!(
            choice.ask(false),
            Some(NameAsk::Definition(name(4, "second"))),
            "the name asked about is at hand"
        );
    }

    #[test]
    fn asking_while_choosing_takes_the_name_the_keyboard_is_on() {
        let mut choice = NameChoice::default();
        choice.start(line(4), false);
        choice.step(true);
        assert_eq!(choice.ask(true), Some(NameAsk::Uses(name(4, "sum"))));
        assert!(!choice.leave());
    }

    #[test]
    fn a_line_without_names_starts_no_choosing() {
        let mut choice = NameChoice::default();
        let bare = NamedLine {
            text: "    }",
            ..line(4)
        };
        assert!(!choice.start(bare, false));
        assert!(!choice.is_choosing());
    }
}
