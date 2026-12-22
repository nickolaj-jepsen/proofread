//! Which name of one diff is meant: the one under the pointer while Ctrl is
//! held, the one clicked last, or the one being chosen with the keyboard.

use gpui_kit::component::Theme;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide, DiffSpanHighlight, DiffTextPosition};
use gpui_kit::{CursorStyle, transparent_black};
use proofread_comparison::Side;

use crate::names::{NameAsk, NamePick, name_at, names_in};

/// A line to choose a name on, with its text.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NamedLine<'a> {
    pub path: &'a str,
    pub side: Side,
    pub line: usize,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// It is known which name is meant.
    Name(NameAsk),
    /// The reviewer is choosing among the names of the line.
    Choosing,
    NoNames,
}

#[derive(Clone, Debug)]
struct Choosing {
    names: Vec<NamePick>,
    at: usize,
    uses: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct NameChoice {
    hovered: Option<NamePick>,
    clicked: Option<NamePick>,
    /// Where choosing starts when the same line is asked about again.
    last: Option<NamePick>,
    choosing: Option<Choosing>,
}

impl NamedLine<'_> {
    fn pick(&self, bytes: std::ops::Range<usize>) -> Option<NamePick> {
        Some(NamePick {
            path: self.path.to_owned(),
            side: self.side,
            line: self.line,
            name: self.text.get(bytes.clone())?.to_owned(),
            bytes,
        })
    }

    fn holds(&self, name: &NamePick) -> bool {
        name.path == self.path && name.side == self.side && name.line == self.line
    }
}

/// The name under the pointer.
pub(crate) fn name_under(hit: &DiffTextPosition) -> Option<NamePick> {
    let position = hit.position();
    let line = NamedLine {
        path: position.path(),
        side: match position.side() {
            DiffSide::Original => Side::Original,
            DiffSide::Modified => Side::Modified,
        },
        line: position.line(),
        text: hit.text(),
    };
    line.pick(name_at(line.text, hit.offset())?)
}

fn ask(name: NamePick, uses: bool) -> NameAsk {
    if uses {
        NameAsk::Uses(name)
    } else {
        NameAsk::Definition(name)
    }
}

impl NameChoice {
    /// For `Diff::on_text_hover`; `held` is whether the modifier that makes
    /// names links is down. Returns whether what is drawn changed.
    pub(crate) fn hover(&mut self, under: Option<NamePick>, held: bool) -> bool {
        let hovered = under.filter(|_| held);
        let changed = self.hovered != hovered;
        self.hovered = hovered;
        changed
    }

    /// For `Diff::on_text_click`: what a click with the modifier asks. Any
    /// other click is remembered, so that a key then asks about that name.
    pub(crate) fn click(&mut self, under: Option<NamePick>, held: bool) -> Option<NameAsk> {
        self.choosing = None;
        if held {
            let name = under?;
            self.last = Some(name.clone());
            return Some(NameAsk::Definition(name));
        }
        self.clicked = under;
        None
    }

    /// What a key asks on this line: about the name being chosen, the one just
    /// clicked or the only one there, and else lets the reviewer choose one.
    pub(crate) fn ask(&mut self, uses: bool, line: Option<NamedLine<'_>>) -> Asked {
        if let Some(choosing) = &mut self.choosing {
            choosing.uses = uses;
            return self.choose().map_or(Asked::NoNames, Asked::Name);
        }
        let Some(line) = line else {
            return Asked::NoNames;
        };
        let clicked = self.clicked.take().filter(|name| line.holds(name));
        let mut names: Vec<NamePick> = names_in(line.text)
            .into_iter()
            .filter_map(|bytes| line.pick(bytes))
            .collect();
        let known = clicked.or_else(|| (names.len() == 1).then(|| names.remove(0)));
        if let Some(name) = known {
            self.last = Some(name.clone());
            return Asked::Name(ask(name, uses));
        }
        if names.is_empty() {
            return Asked::NoNames;
        }
        let at = names
            .iter()
            .position(|name| self.last.as_ref() == Some(name))
            .unwrap_or(0);
        self.choosing = Some(Choosing { names, at, uses });
        Asked::Choosing
    }

    pub(crate) fn is_choosing(&self) -> bool {
        self.choosing.is_some()
    }

    /// The name the keyboard is on.
    pub(crate) fn chosen(&self) -> Option<&NamePick> {
        let choosing = self.choosing.as_ref()?;
        choosing.names.get(choosing.at)
    }

    /// Goes to the next or the previous name of the line, around its ends.
    pub(crate) fn step(&mut self, forward: bool) {
        if let Some(Choosing { names, at, .. }) = &mut self.choosing {
            let by = if forward { 1 } else { names.len() - 1 };
            *at = (*at + by) % names.len();
        }
    }

    /// Ends the choosing with the name it is on.
    pub(crate) fn choose(&mut self) -> Option<NameAsk> {
        let mut choosing = self.choosing.take()?;
        let name = choosing.names.swap_remove(choosing.at);
        self.last = Some(name.clone());
        Some(ask(name, choosing.uses))
    }

    /// Ends the choosing without a name. Returns whether there was any.
    pub(crate) fn leave(&mut self) -> bool {
        self.choosing.take().is_some()
    }

    /// For another text or another review.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// For `Diff::text_cursor`.
    pub(crate) fn cursor(&self) -> Option<CursorStyle> {
        self.hovered.as_ref().map(|_| CursorStyle::PointingHand)
    }

    /// For `Diff::span_highlights`.
    pub(crate) fn highlights(&self, theme: &Theme) -> Vec<DiffSpanHighlight> {
        let underlined = |name: &NamePick| {
            span(name)
                .with_background(transparent_black())
                .with_underline()
        };
        let mut highlights: Vec<DiffSpanHighlight> = self
            .hovered
            .iter()
            .map(|name| underlined(name).with_foreground(theme.link))
            .collect();
        if let Some(choosing) = &self.choosing {
            highlights.extend(choosing.names.iter().enumerate().map(|(at, name)| {
                if at == choosing.at {
                    span(name)
                        .with_background(theme.primary)
                        .with_foreground(theme.primary_foreground)
                } else {
                    underlined(name)
                }
            }));
        }
        highlights
    }
}

fn span(name: &NamePick) -> DiffSpanHighlight {
    let side = match name.side {
        Side::Original => DiffSide::Original,
        Side::Modified => DiffSide::Modified,
    };
    DiffSpanHighlight::new(
        DiffLinePosition::new(name.path.clone(), side, name.line),
        name.bytes.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "let total = sum(first, second);";

    fn line(line: usize, text: &str) -> NamedLine<'_> {
        NamedLine {
            path: "src/lib.rs",
            side: Side::Modified,
            line,
            text,
        }
    }

    fn name(at: usize, word: &str) -> NamePick {
        let start = TEXT.find(word).unwrap();
        line(at, TEXT).pick(start..start + word.len()).unwrap()
    }

    #[test]
    fn a_name_is_a_link_only_while_the_modifier_is_held() {
        let mut choice = NameChoice::default();
        assert!(!choice.hover(Some(name(4, "sum")), false));
        assert_eq!(choice.cursor(), None);
        assert!(choice.hover(Some(name(4, "sum")), true));
        assert_eq!(choice.cursor(), Some(CursorStyle::PointingHand));
        assert!(!choice.hover(Some(name(4, "sum")), true));
        assert!(choice.hover(Some(name(4, "sum")), false));
    }

    #[test]
    fn a_click_with_the_modifier_asks_and_a_plain_one_is_left_to_the_line() {
        let mut choice = NameChoice::default();
        assert_eq!(
            choice.click(Some(name(4, "sum")), true),
            Some(NameAsk::Definition(name(4, "sum")))
        );
        assert_eq!(choice.click(None, true), None);
        assert_eq!(choice.click(Some(name(4, "sum")), false), None);
    }

    #[test]
    fn a_key_asks_about_the_name_just_clicked_on_the_line() {
        let mut choice = NameChoice::default();
        choice.click(Some(name(4, "second")), false);
        assert_eq!(
            choice.ask(true, Some(line(4, TEXT))),
            Asked::Name(NameAsk::Uses(name(4, "second")))
        );
        choice.click(Some(name(4, "second")), false);
        assert_eq!(choice.ask(false, Some(line(5, TEXT))), Asked::Choosing);
    }

    #[test]
    fn the_only_name_of_a_line_is_asked_about_at_once() {
        let mut choice = NameChoice::default();
        assert!(matches!(
            choice.ask(false, Some(line(4, "    total"))),
            Asked::Name(NameAsk::Definition(name)) if name.name == "total"
        ));
        assert_eq!(choice.ask(false, Some(line(4, "    }"))), Asked::NoNames);
        assert_eq!(choice.ask(false, None), Asked::NoNames);
    }

    #[test]
    fn names_are_stepped_through_around_the_ends_and_the_chosen_one_is_asked_about() {
        let mut choice = NameChoice::default();
        assert_eq!(choice.ask(true, Some(line(4, TEXT))), Asked::Choosing);
        let first = choice.chosen().cloned().unwrap();
        choice.step(false);
        assert_eq!(choice.chosen(), Some(&name(4, "second")));
        choice.step(true);
        assert_eq!(choice.chosen(), Some(&first));
        choice.step(false);
        assert_eq!(choice.choose(), Some(NameAsk::Uses(name(4, "second"))));
        assert!(!choice.is_choosing());

        assert_eq!(choice.ask(false, Some(line(4, TEXT))), Asked::Choosing);
        assert_eq!(choice.chosen(), Some(&name(4, "second")));
        assert!(choice.leave());
        assert!(!choice.leave());
    }

    #[test]
    fn asking_again_while_choosing_takes_the_name_the_keyboard_is_on() {
        let mut choice = NameChoice::default();
        choice.ask(false, Some(line(4, TEXT)));
        let on = choice.chosen().cloned().unwrap();
        assert_eq!(choice.ask(true, None), Asked::Name(NameAsk::Uses(on)));
    }

    #[test]
    fn every_name_of_the_line_is_marked_while_one_is_chosen() {
        let mut choice = NameChoice::default();
        choice.ask(false, Some(line(4, TEXT)));
        let names = names_in(TEXT).len();
        assert_eq!(choice.highlights(&Theme::default()).len(), names);
        choice.clear();
        assert!(choice.highlights(&Theme::default()).is_empty());
    }
}
