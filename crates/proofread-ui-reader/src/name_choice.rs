//! Which name of the code is meant: the one under the pointer, the one at hand
//! or the one being chosen with the keyboard, in a diff and in a file's page.

use std::ops::Range;

use gpui_kit::component::Theme;
use gpui_kit::component::diff::{DiffLinePosition, DiffSpanHighlight, DiffTextPosition};
use gpui_kit::{SharedString, transparent_black};

use crate::names::{name_at, names_in};

/// A name as the diff draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShownName {
    pub(crate) at: DiffLinePosition,
    /// The whole line.
    pub(crate) text: SharedString,
    pub(crate) bytes: Range<usize>,
}

/// A name, and whether its uses are asked for rather than its definition.
pub(crate) type Asked = (ShownName, bool);

/// With the keyboard, along one line.
#[derive(Debug)]
struct Choosing {
    names: Vec<ShownName>,
    at: usize,
    uses: bool,
}

#[derive(Debug, Default)]
pub(crate) struct NameChoice {
    hovered: Option<ShownName>,
    /// The one clicked or asked about last, until the reviewer is at another
    /// line.
    at_hand: Option<ShownName>,
    choosing: Option<Choosing>,
}

impl ShownName {
    pub(crate) fn under(hit: &DiffTextPosition) -> Option<Self> {
        Self::on(hit.position(), hit.text(), hit.offset())
    }

    /// The name this byte is part of. A pointer is on the byte, not after it.
    fn on(at: &DiffLinePosition, text: &SharedString, offset: usize) -> Option<Self> {
        let bytes = name_at(text, offset).filter(|bytes| bytes.contains(&offset))?;
        Some(Self {
            at: at.clone(),
            text: text.clone(),
            bytes,
        })
    }

    pub(crate) fn words(&self) -> &str {
        &self.text[self.bytes.clone()]
    }
}

impl NameChoice {
    /// Returns whether what is drawn changed.
    pub(crate) fn hover(&mut self, name: Option<ShownName>) -> bool {
        let changed = self.hovered != name;
        self.hovered = name;
        changed
    }

    pub(crate) fn hovered(&self) -> Option<&ShownName> {
        self.hovered.as_ref()
    }

    pub(crate) fn click(&mut self, name: Option<ShownName>) {
        self.choosing = None;
        self.at_hand = name;
    }

    pub(crate) fn at_hand(&self) -> Option<&ShownName> {
        self.at_hand.as_ref()
    }

    /// Lets the reviewer choose among the names of a line, if it has any.
    pub(crate) fn start(&mut self, at: &DiffLinePosition, text: &SharedString, uses: bool) -> bool {
        let names: Vec<ShownName> = names_in(text)
            .into_iter()
            .map(|bytes| ShownName {
                at: at.clone(),
                text: text.clone(),
                bytes,
            })
            .collect();
        self.choosing = (!names.is_empty()).then_some(Choosing { names, at: 0, uses });
        self.choosing.is_some()
    }

    pub(crate) fn is_choosing(&self) -> bool {
        self.choosing.is_some()
    }

    fn chosen(&self) -> Option<&ShownName> {
        let Choosing { names, at, .. } = self.choosing.as_ref()?;
        Some(&names[*at])
    }

    /// The name the keyboard is on, and where it is among those of the line.
    pub(crate) fn chosen_words(&self) -> Option<String> {
        let Choosing { names, at, .. } = self.choosing.as_ref()?;
        let (name, of) = (names[*at].words(), names.len());
        Some(format!("{name}, name {} of {of} on the line", at + 1))
    }

    pub(crate) fn step(&mut self, forward: bool) {
        if let Some(Choosing { names, at, .. }) = &mut self.choosing {
            *at = if forward {
                (*at + 1).min(names.len() - 1)
            } else {
                at.saturating_sub(1)
            };
        }
    }

    /// Ends the choosing with the name it is on.
    pub(crate) fn choose(&mut self) -> Option<Asked> {
        let mut choosing = self.choosing.take()?;
        let name = choosing.names.swap_remove(choosing.at);
        self.at_hand = Some(name.clone());
        Some((name, choosing.uses))
    }

    /// Ends the choosing without a name. Returns whether there was any.
    pub(crate) fn leave(&mut self) -> bool {
        self.choosing.take().is_some()
    }

    /// The reviewer is at this line now, or at none.
    pub(crate) fn leave_line_for(&mut self, line: Option<&DiffLinePosition>) {
        self.choosing = None;
        self.at_hand.take_if(|name| line != Some(&name.at));
    }

    /// `is_link` is whether the key that makes the name under the pointer a
    /// link is down.
    pub(crate) fn highlights(&self, is_link: bool, theme: &Theme) -> Vec<DiffSpanHighlight> {
        let chosen = self.chosen().map(|name| {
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

fn span(name: &ShownName) -> DiffSpanHighlight {
    DiffSpanHighlight::new(name.at.clone(), name.bytes.clone())
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::diff::DiffSide;

    use super::*;

    const TEXT: &str = "let total = sum(first, second);";

    fn line(line: usize) -> DiffLinePosition {
        DiffLinePosition::new("src/lib.rs", DiffSide::Modified, line)
    }

    fn on(at: usize, offset: usize) -> Option<ShownName> {
        ShownName::on(&line(at), &TEXT.into(), offset)
    }

    fn name(at: usize, word: &str) -> ShownName {
        on(at, TEXT.find(word).unwrap()).unwrap()
    }

    fn started(uses: bool) -> NameChoice {
        let mut choice = NameChoice::default();
        assert!(choice.start(&line(4), &TEXT.into(), uses));
        choice
    }

    #[test]
    fn a_pointer_just_after_a_name_is_not_on_it() {
        let after = TEXT.find("sum").unwrap() + 3;
        assert_eq!(on(4, after), None);
        assert_eq!(on(4, after - 1), Some(name(4, "sum")));
    }

    #[test]
    fn the_name_clicked_is_at_hand_until_the_reviewer_is_at_another_line() {
        let mut choice = NameChoice::default();
        choice.click(Some(name(4, "second")));
        choice.leave_line_for(Some(&line(4)));
        assert_eq!(choice.at_hand(), Some(&name(4, "second")));
        choice.leave_line_for(Some(&line(5)));
        assert_eq!(choice.at_hand(), None);
    }

    #[test]
    fn names_are_stepped_through_to_the_ends_and_the_chosen_one_is_asked_about() {
        let mut choice = started(true);
        let first = Some("total, name 1 of 4 on the line".to_owned());
        assert_eq!(choice.chosen_words(), first);
        choice.step(false);
        assert_eq!(choice.chosen_words(), first);
        for _ in 0..9 {
            choice.step(true);
        }
        assert_eq!(
            choice.chosen_words().as_deref(),
            Some("second, name 4 of 4 on the line")
        );
        assert_eq!(choice.choose(), Some((name(4, "second"), true)));
        assert!(!choice.is_choosing());
        assert_eq!(choice.at_hand(), Some(&name(4, "second")));
    }

    #[test]
    fn a_line_without_names_starts_no_choosing() {
        let mut choice = started(false);
        assert!(!choice.start(&line(5), &"    }".into(), false));
        assert!(!choice.is_choosing());
    }
}
