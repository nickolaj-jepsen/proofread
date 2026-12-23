//! Going to where a name leads, and back: a line of the diff, or a file that
//! covers it for as long as it is read.

use gpui_kit::Focusable as _;
use proofread_comparison::Side;
use proofread_language::{Found, Source};
use proofread_preferences::WRAP_LINES;
use proofread_ui_reader::source_page::{SourceEvent, SourcePage, SourceStanding, SourceText};

use super::code::{Work, has_language};
use super::*;
use crate::code::{CodeService, service};

/// The oldest is forgotten first.
const MOST_PLACES: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// A line of the review's diff, by the name the review has for the file.
    Diff {
        path: String,
        side: Side,
        line: usize,
    },
    /// A line of a file of the tree on one side, by its path in that tree.
    File {
        side: Side,
        path: String,
        line: usize,
    },
    /// A file of a dependency, which an answer about one side named.
    Outside {
        side: Side,
        source: Source,
        line: usize,
    },
}

impl Place {
    fn is_same_file(&self, other: &Self) -> bool {
        let mut other = other.clone();
        *other.line_mut() = self.line();
        *self == other
    }

    fn line(&self) -> usize {
        match self {
            Self::Diff { line, .. } | Self::File { line, .. } | Self::Outside { line, .. } => *line,
        }
    }

    fn line_mut(&mut self) -> &mut usize {
        match self {
            Self::Diff { line, .. } | Self::File { line, .. } | Self::Outside { line, .. } => line,
        }
    }
}

/// Where the reviewer was before, and before going back.
#[derive(Debug, Default)]
pub(super) struct Trail {
    behind: Vec<Place>,
    ahead: Vec<Place>,
}

impl Trail {
    /// From here to somewhere new.
    fn leave(&mut self, here: Option<Place>) {
        self.ahead.clear();
        Self::keep(&mut self.behind, here);
    }

    fn back(&mut self, here: Option<Place>) -> Option<Place> {
        let to = self.behind.pop()?;
        Self::keep(&mut self.ahead, here);
        Some(to)
    }

    fn forward(&mut self, here: Option<Place>) -> Option<Place> {
        let to = self.ahead.pop()?;
        Self::keep(&mut self.behind, here);
        Some(to)
    }

    fn keep(places: &mut Vec<Place>, here: Option<Place>) {
        let Some(here) = here.filter(|here| places.last() != Some(here)) else {
            return;
        };
        if places.len() == MOST_PLACES {
            places.remove(0);
        }
        places.push(here);
    }

    pub(super) fn has_behind(&self) -> bool {
        !self.behind.is_empty()
    }

    pub(super) fn has_ahead(&self) -> bool {
        !self.ahead.is_empty()
    }
}

/// The file that is read in place of the diff.
#[derive(Default)]
pub(super) struct Page {
    view: Option<(Entity<SourcePage>, Subscription)>,
    place: Option<Place>,
    read: Option<Work>,
}

impl Page {
    pub(super) fn shown(&self) -> Option<&Entity<SourcePage>> {
        let (view, _) = self.view.as_ref()?;
        self.place.is_some().then_some(view)
    }

    pub(super) fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    pub(super) fn set_wrap(&self, wrap: bool, cx: &mut Context<Proofread>) {
        if let Some((view, _)) = &self.view {
            view.update(cx, |page, cx| page.set_wrap(wrap, cx));
        }
    }
}

impl Proofread {
    pub(super) fn place_of(&self, found: &Found, side: Side, cx: &App) -> Place {
        let line = found.line;
        match &found.source {
            Source::Tree(path) => match self.changed_file(side, path, cx) {
                Some(path) => Place::Diff { path, side, line },
                None => Place::File {
                    side,
                    path: path.clone(),
                    line,
                },
            },
            source @ Source::Outside { .. } => Place::Outside {
                side,
                source: source.clone(),
                line,
            },
        }
    }

    fn place_now(&self, window: &Window, cx: &App) -> Option<Place> {
        let Some(page) = self.code.page.shown() else {
            let (path, side, line) = self.detail.read(cx).place_at_hand(cx)?;
            return Some(Place::Diff { path, side, line });
        };
        let mut place = self.code.page.place()?.clone();
        if let Some(line) = page.read(cx).line_at_hand(window, cx) {
            *place.line_mut() = line;
        }
        Some(place)
    }

    pub(super) fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        // Going there moves what "here" is read from.
        let here = self.place_now(window, cx);
        if self.show_place(place, window, cx) {
            self.code.trail.leave(here);
        }
    }

    pub(super) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place_now(window, cx);
        match self.code.trail.back(here) {
            Some(place) => self.step_to(place, window, cx),
            None if self.code.page.shown().is_some() => self.close_page(window, cx),
            None => self.say_of_code("There is no earlier place to go back to.", cx),
        }
    }

    pub(super) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place_now(window, cx);
        match self.code.trail.forward(here) {
            Some(place) => self.step_to(place, window, cx),
            None => self.say_of_code("There is no later place to go forward to.", cx),
        }
    }

    fn step_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_place(place, window, cx) {
            self.say_of_code("That place is no longer in this review.", cx);
        }
    }

    /// `false` when there is nothing of it to show.
    fn show_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.quiet_code_note(cx);
        self.close_card(cx);
        self.close_narrow_list(window, cx);
        let Place::Diff { path, side, line } = &place else {
            self.open_page(place, window, cx);
            return true;
        };
        let (side, line) = (*side, *line);
        let is_shown = self.detail.update(cx, |detail, cx| {
            detail.reveal_line(path, side, line, window, cx)
        });
        if is_shown {
            self.code.page.forget();
            cx.notify();
            return true;
        }
        // The diff has the file but not its text, so it is read whole.
        let has_side = self
            .detail
            .read(cx)
            .comparison()
            .and_then(|comparison| comparison.files().iter().find(|file| file.path() == path))
            .is_some_and(|file| super::code_ground::side_of(file, side).version().is_some());
        match self.path_in_tree(path, side, cx) {
            Ok(path) if has_side => {
                self.open_page(Place::File { side, path, line }, window, cx);
                true
            }
            _ => false,
        }
    }

    fn open_page(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let Some(service) = service(cx) else {
            return;
        };
        let page = self.page_view(window, cx);
        let before = self.code.page.place.replace(place.clone());
        self.code.page.read = None;
        let names: Option<fn(&str) -> bool> = match &place {
            Place::Outside { .. } => None,
            Place::File { .. } | Place::Diff { .. } => Some(has_language),
        };
        let held = page.read(cx).source().cloned();
        page.update(cx, |page, cx| page.set_names(names, cx));
        page.focus_handle(cx).focus(window, cx);
        cx.notify();
        // Another line of the same file needs no reading.
        if let Some(held) = held
            && before.is_some_and(|before| before.is_same_file(&place))
        {
            let line = place.line();
            return page.update(cx, |page, cx| page.show(SourceText { line, ..held }, cx));
        }
        self.read_page(&page, place, service, cx);
    }

    fn page_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<SourcePage> {
        if let Some((view, _)) = &self.code.page.view {
            return view.clone();
        }
        let view = cx.new(|cx| SourcePage::new(window, cx));
        let wrap = self.preferences.read(cx).get(&WRAP_LINES);
        view.update(cx, |page, cx| page.set_wrap(wrap, cx));
        let heard = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            SourceEvent::Name(ask) => this.on_name(ask, true, window, cx),
            SourceEvent::Back => this.go_back(window, cx),
            SourceEvent::Retry => {
                if let Some(place) = this.code.page.place().cloned() {
                    this.open_page(place, window, cx);
                }
            }
        });
        self.code.page.view = Some((view.clone(), heard));
        view
    }

    fn read_page(
        &mut self,
        page: &Entity<SourcePage>,
        place: Place,
        service: CodeService,
        cx: &mut Context<Self>,
    ) {
        let (Place::File { side, .. } | Place::Outside { side, .. } | Place::Diff { side, .. }) =
            &place;
        let ground = self.ground(*side, &service, cx);
        let (path, revision, standing) = match &place {
            Place::File { path, side, .. } => (
                self.shown_path(path),
                ground.as_ref().map(|it| it.at_words()).unwrap_or_default(),
                if self.changed_file(*side, path, cx).is_some() {
                    SourceStanding::Changed
                } else {
                    SourceStanding::Unchanged
                },
            ),
            Place::Outside {
                source: Source::Outside { label, .. },
                ..
            } => (label.clone(), String::new(), SourceStanding::Outside),
            Place::Outside { .. } | Place::Diff { .. } => return,
        };
        page.update(cx, |page, cx| {
            page.show_loading(path.clone(), revision.clone(), cx);
        });
        let ground = match ground {
            Ok(ground) => ground,
            Err(problem) => return page.update(cx, |page, cx| page.show_problem(problem, cx)),
        };
        let line = place.line();
        let page = page.downgrade();
        self.code.page.read = Some(Work::begin(cx, async move |_, cx, stopped| {
            let read = cx.background_spawn(async move {
                match &place {
                    Place::Outside { source, .. } => ground
                        .host()
                        .read_outside(&service.languages, source)
                        .map_err(|problem| problem.message().to_owned()),
                    Place::File { path, .. } | Place::Diff { path, .. } => {
                        let held = match ground.look()? {
                            Some(held) => held,
                            None => ground.fetch(&service, &stopped)?,
                        };
                        held.host
                            .read_tree_file(&held.path, &held.tree, path)
                            .map_err(|problem| problem.message().to_owned())
                    }
                }
            });
            let text = read.await;
            page.update(cx, |page, cx| match text {
                Ok(text) => page.show(
                    SourceText {
                        path,
                        revision,
                        text: text.into(),
                        line,
                        standing,
                    },
                    cx,
                ),
                Err(problem) => page.show_problem(problem, cx),
            })
            .ok();
        }));
    }

    /// Before something else moves the diff that the page covers. The page can
    /// be gone back to.
    pub(super) fn leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.code.page.shown().is_some() {
            let here = self.place_now(window, cx);
            self.code.trail.leave(here);
            self.close_page(window, cx);
        }
    }

    fn close_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_keyboard = self.detail_focus.contains_focused(window, cx);
        self.close_card(cx);
        self.code.page.forget();
        if has_keyboard {
            self.focus_reading(window, cx);
        }
        cx.notify();
    }

    pub(super) fn move_selected_line(
        &mut self,
        delta: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.code.page.shown().cloned() {
            Some(page) => page.update(cx, |page, cx| {
                page.move_selected_line(delta, extend, window, cx);
            }),
            None => self.detail.update(cx, |detail, cx| {
                detail.move_selected_line(delta, extend, window, cx);
            }),
        }
    }

    /// The keyboard goes to what is read: the page, or else the diff.
    pub(super) fn focus_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.code.page.shown() {
            Some(page) => page.focus_handle(cx).focus(window, cx),
            None => self
                .detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize) -> Place {
        Place::File {
            side: Side::Modified,
            path: "a.rs".to_owned(),
            line,
        }
    }

    #[test]
    fn back_and_forward_walk_the_places_that_were_left() {
        let mut trail = Trail::default();
        assert_eq!(trail.back(Some(at(1))), None);
        trail.leave(Some(at(1)));
        trail.leave(Some(at(2)));
        assert_eq!(trail.back(Some(at(3))), Some(at(2)));
        assert_eq!(trail.back(Some(at(2))), Some(at(1)));
        assert!(!trail.has_behind());
        assert_eq!(trail.forward(Some(at(1))), Some(at(2)));
        // The line that was read meanwhile is the one that is come back to.
        assert_eq!(trail.forward(Some(at(20))), Some(at(3)));
        assert_eq!(trail.forward(Some(at(3))), None);
        assert_eq!(trail.back(Some(at(3))), Some(at(20)));
    }

    #[test]
    fn going_somewhere_new_forgets_what_was_ahead() {
        let mut trail = Trail::default();
        trail.leave(Some(at(1)));
        trail.back(Some(at(2)));
        assert!(trail.has_ahead());
        trail.leave(Some(at(1)));
        assert!(!trail.has_ahead());
        assert_eq!(trail.back(None), Some(at(1)));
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
        assert_eq!(trail.behind[0], at(10));
    }

    #[test]
    fn another_line_is_the_same_file() {
        assert!(at(1).is_same_file(&at(9)));
        let other = Place::File {
            side: Side::Original,
            path: "a.rs".to_owned(),
            line: 1,
        };
        assert!(!at(1).is_same_file(&other));
    }
}
