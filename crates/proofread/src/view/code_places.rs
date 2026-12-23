//! Where the reviewer has been, and the way back: lines of the diff, and what
//! was looked up over it.

use proofread_comparison::Side;

use super::lookup::Lookup;
use super::*;

/// The oldest is forgotten first.
const MOST_PLACES: usize = 50;

#[derive(Clone)]
pub(super) enum Place {
    /// A line of the review's diff, by the name the review has for the file.
    Diff {
        path: String,
        side: Side,
        line: usize,
    },
    /// As its list was left.
    Lookup(Box<Lookup>),
}

impl Place {
    fn is_same_line(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Diff { path, side, line },
                Self::Diff {
                    path: other_path,
                    side: other_side,
                    line: other_line,
                },
            ) => path == other_path && side == other_side && line == other_line,
            _ => false,
        }
    }
}

/// Where the reviewer was before, and before going back.
#[derive(Default)]
pub(super) struct Trail {
    behind: Vec<Place>,
    /// How many of those before are no longer kept.
    dropped: usize,
    ahead: Vec<Place>,
}

impl Trail {
    /// From here to somewhere new.
    pub(super) fn leave(&mut self, here: Option<Place>) {
        self.ahead.clear();
        self.keep_behind(here);
    }

    fn keep_behind(&mut self, here: Option<Place>) {
        self.dropped += usize::from(Self::keep(&mut self.behind, here));
    }

    fn back(&mut self, here: Option<Place>) -> Option<Place> {
        let to = self.behind.pop()?;
        Self::keep(&mut self.ahead, here);
        Some(to)
    }

    fn forward(&mut self, here: Option<Place>) -> Option<Place> {
        let to = self.ahead.pop()?;
        self.keep_behind(here);
        Some(to)
    }

    /// Whether the oldest had to go for it.
    fn keep(places: &mut Vec<Place>, here: Option<Place>) -> bool {
        let is_last = |here: &Place| places.last().is_some_and(|last| last.is_same_line(here));
        let Some(here) = here.filter(|here| !is_last(here)) else {
            return false;
        };
        let is_full = places.len() == MOST_PLACES;
        if is_full {
            places.remove(0);
        }
        places.push(here);
        is_full
    }

    /// How many places were left on the way here, with those no longer kept.
    pub(super) fn depth(&self) -> usize {
        self.dropped + self.behind.len()
    }

    pub(super) fn ends_at(&self, place: Option<&Place>) -> bool {
        let ends = self.behind.last().zip(place);
        ends.is_some_and(|(last, place)| last.is_same_line(place))
    }

    /// Forgets the places that were left after there were this many, and those
    /// that were gone back from.
    pub(super) fn cut(&mut self, depth: usize) {
        self.behind.truncate(depth.saturating_sub(self.dropped));
        self.ahead.clear();
    }

    pub(super) fn forget_lookups(&mut self, is_gone: impl Fn(&Lookup) -> bool) {
        for places in [&mut self.behind, &mut self.ahead] {
            places.retain(|place| !matches!(place, Place::Lookup(lookup) if is_gone(lookup)));
        }
    }

    pub(super) fn has_behind(&self) -> bool {
        !self.behind.is_empty()
    }

    pub(super) fn has_ahead(&self) -> bool {
        !self.ahead.is_empty()
    }
}

impl Proofread {
    pub(super) fn place_now(&self, cx: &App) -> Option<Place> {
        if let Some(lookup) = self.lookup() {
            return Some(Place::Lookup(Box::new(lookup.at_rest())));
        }
        let (path, side, line) = self.detail.read(cx).place_at_hand(cx)?;
        Some(Place::Diff { path, side, line })
    }

    pub(super) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place_now(cx);
        match self.code.trail.back(here) {
            Some(place) => self.step_to(place, window, cx),
            None => self.say_of_code("There is no earlier place to go back to.", cx),
        }
    }

    pub(super) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place_now(cx);
        match self.code.trail.forward(here) {
            Some(place) => self.step_to(place, window, cx),
            None => self.say_of_code("There is no later place to go forward to.", cx),
        }
    }

    fn step_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        match place {
            Place::Lookup(lookup) => self.show_lookup(*lookup, window, cx),
            Place::Diff { path, side, line } => {
                if !self.go_to_line(&path, side, line, window, cx) {
                    self.say_of_code("That place is no longer in this review.", cx);
                }
            }
        }
    }

    /// `false` when the diff has no such line.
    pub(super) fn go_to_line(
        &mut self,
        path: &str,
        side: Side,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.quiet_code_note(cx);
        self.close_overlay(window, cx);
        self.close_card(cx);
        self.close_narrow_list(window, cx);
        self.detail.update(cx, |detail, cx| {
            detail.reveal_line(path, side, line, window, cx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize) -> Place {
        Place::Diff {
            side: Side::Modified,
            path: "a.rs".to_owned(),
            line,
        }
    }

    fn line(place: Option<Place>) -> Option<usize> {
        match place? {
            Place::Diff { line, .. } => Some(line),
            Place::Lookup(_) => None,
        }
    }

    #[test]
    fn back_and_forward_walk_the_places_that_were_left() {
        let mut trail = Trail::default();
        assert!(trail.back(Some(at(1))).is_none());
        trail.leave(Some(at(1)));
        trail.leave(Some(at(2)));
        assert_eq!(line(trail.back(Some(at(3)))), Some(2));
        assert_eq!(line(trail.back(Some(at(2)))), Some(1));
        assert!(!trail.has_behind());
        assert_eq!(line(trail.forward(Some(at(1)))), Some(2));
        // The line that was read meanwhile is the one that is come back to.
        assert_eq!(line(trail.forward(Some(at(20)))), Some(3));
        assert!(trail.forward(Some(at(3))).is_none());
        assert_eq!(line(trail.back(Some(at(3)))), Some(20));
    }

    #[test]
    fn going_somewhere_new_forgets_what_was_ahead() {
        let mut trail = Trail::default();
        trail.leave(Some(at(1)));
        trail.back(Some(at(2)));
        assert!(trail.has_ahead());
        trail.leave(Some(at(1)));
        assert!(!trail.has_ahead());
        assert_eq!(line(trail.back(None)), Some(1));
        assert!(!trail.has_ahead(), "nowhere is no place to go forward to");
    }

    #[test]
    fn only_the_last_places_are_kept_and_none_twice_in_a_row() {
        let mut trail = Trail::default();
        for line in 0..MOST_PLACES + 10 {
            trail.leave(Some(at(line)));
            trail.leave(Some(at(line)));
        }
        assert_eq!(trail.behind.len(), MOST_PLACES);
        assert!(trail.behind[0].is_same_line(&at(10)));
        assert_eq!(trail.depth(), MOST_PLACES + 10, "each still counts");
        trail.cut(13);
        assert_eq!(line(trail.back(None)), Some(12));
        trail.cut(3);
        assert!(!trail.has_behind(), "those are no longer kept");
    }
}
