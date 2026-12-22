use super::*;
use crate::lines::{self, Spot};
use gpui_kit::component::WindowExt as _;

pub(super) const CURSOR: &str = "proofread-cursor";

/// The lines of the file a finding on this selection is about. The diff numbers
/// each end on its own side, and a finding is on one.
pub(super) fn run_of(range: &DiffLineRange, lines: &[lines::PatchLine]) -> LinePick {
    let start = Spot {
        side: side_of(range.side()),
        line: range.start(),
    };
    let end = Spot {
        side: side_of(range.end_side()),
        line: range.end(),
    };
    let (first, last) = lines::run_between(lines, start, end).unwrap_or((end, end));
    LinePick {
        path: range.path().to_string(),
        side: last.side,
        first: first.line,
        line: last.line,
    }
}

impl ReviewDetail {
    pub(super) fn run_selected(&self, range: &DiffLineRange) -> LinePick {
        let file = self
            .scroll
            .index_of(range.path())
            .and_then(|index| self.shown.as_ref()?.files.get(index));
        run_of(range, file.map_or(&[], |file| &file.lines))
    }

    /// What waits to be written on where a finding on these lines goes. On one
    /// line that is also a run that ends there, whose marker is on that line.
    pub fn waiting_at(&self, pick: &LinePick) -> Option<LinePick> {
        if self.waiting.contains(&pick.place()) {
            return Some(pick.clone());
        }
        self.waiting
            .iter()
            .filter(|_| !pick.is_run())
            .filter_map(LinePick::of_place)
            .find(|run| (&run.path, run.side, run.line) == (&pick.path, pick.side, pick.line))
    }

    /// Selects what a finding is being written on, so that a selection across
    /// both sides shows which of its lines that is. Words that are selected in
    /// place of their line stay so.
    pub fn show_run(&mut self, pick: &LinePick, cx: &mut Context<Self>) {
        if !pick.is_run() && self.diff.read(cx).selected_lines().is_none() {
            return;
        }
        self.leave_names(cx);
        let range = DiffLineRange::new(
            pick.path.clone(),
            diff_side(pick.side),
            pick.first,
            pick.line,
        );
        self.picked = Some(pick.clone());
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
    }

    pub fn move_selected_line(
        &mut self,
        delta: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.diff.read(cx).selected_lines() else {
            if let Some(pick) = self.select_current_line(window, cx) {
                self.reveal_selection(&pick, cx);
            }
            return;
        };
        let path = range.path().to_string();
        let Some(index) = self.scroll.index_of(&path) else {
            return;
        };
        let cursor = Spot {
            side: side_of(range.end_side()),
            line: range.end(),
        };
        let Some(held) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.get(index))
            .map(|file| file.lines.clone())
        else {
            return;
        };
        let folding = lines::Folding::of(self.diff.read(cx));
        let shown = lines::shown(&held, folding);
        if let Some(next) = lines::step(&held, &shown, cursor, delta) {
            self.select_spot(path, next, extend.then_some(range), cx);
            return;
        }
        if extend {
            return;
        }
        let mut at = index;
        let entered = loop {
            let Some(neighbour) = self.listed_neighbour(at, delta > 0) else {
                return;
            };
            at = neighbour;
            let lines = &self.shown.as_ref().map(|shown| &shown.files[at].lines);
            let spot = lines.and_then(|lines| {
                let shown = lines::shown(lines, folding);
                if delta > 0 {
                    lines::first(lines, &shown)
                } else {
                    lines::last(lines, &shown)
                }
            });
            if let Some(spot) = spot {
                break spot;
            }
        };
        match self.layout() {
            Layout::Single => {
                self.scroll.select(at, 0, true);
                self.reveal_file(cx);
            }
            Layout::Continuous => self.follow_scroll(at, cx),
        }
        let entered_path = self
            .shown
            .as_ref()
            .map(|shown| shown.files[at].path.clone());
        if let Some(path) = entered_path {
            self.select_spot(path, entered, None, cx);
        }
    }

    fn select_spot(
        &mut self,
        path: String,
        spot: Spot,
        run: Option<DiffLineRange>,
        cx: &mut Context<Self>,
    ) {
        let side = diff_side(spot.side);
        self.leave_line_for(Some(&DiffLinePosition::new(path.clone(), side, spot.line)));
        let range = match run {
            Some(run) => DiffLineRange::new(path.clone(), run.side(), run.start(), spot.line)
                .with_end_side(side),
            None => DiffLineRange::new(path.clone(), side, spot.line, spot.line),
        };
        self.picked = Some(self.run_selected(&range));
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        self.reveal_selection(&LinePick::one(path, spot.side, spot.line), cx);
    }

    /// With `words` the click is the second or third of a run, which selected
    /// the text under it. The line is still where a finding goes, but it is no
    /// longer shown as selected: copying would take it in place of the words.
    pub(super) fn click_line(
        &mut self,
        position: DiffLinePosition,
        words: bool,
        cx: &mut Context<Self>,
    ) {
        self.leave_line_for(Some(&position));
        let path = position.path().clone();
        let (side, line) = (position.side(), position.line());
        self.picked = Some(LinePick::one(path.to_string(), side_of(side), line));
        self.let_go_at = Some(self.scroll.top_lines(cx));
        let range = (!words).then(|| DiffLineRange::new(path, side, line, line));
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(range, cx));
        cx.notify();
    }

    /// Ask for the line to be on screen once the next frame has said whether it
    /// is.
    pub(super) fn reveal_selection(&mut self, pick: &LinePick, cx: &mut Context<Self>) {
        self.reveal = Some(DiffLinePosition::new(
            pick.path.clone(),
            diff_side(pick.side),
            pick.line,
        ));
        cx.notify();
    }

    pub(super) fn cursor_marker(&self, cx: &App) -> Option<DiffGutterMarker> {
        let range = self.diff.read(cx).selected_lines()?;
        let side = |side: DiffSide| {
            if side == DiffSide::Original {
                "original"
            } else {
                "modified"
            }
        };
        let words = if range.start() == range.end() && range.side() == range.end_side() {
            format!(
                "Selected: line {} of {} ({} side)",
                range.end(),
                range.path(),
                side(range.end_side())
            )
        } else {
            format!(
                "Selected: from line {} ({} side) to line {} ({} side) of {}",
                range.start(),
                side(range.side()),
                range.end(),
                side(range.end_side()),
                range.path()
            )
        };
        let words = if self.waiting_at(&self.run_selected(&range)).is_some() {
            format!("{words}. A draft finding is waiting here")
        } else {
            words
        };
        Some(
            DiffGutterMarker::new(
                ElementId::Name(CURSOR.into()),
                DiffLinePosition::new(range.path().clone(), range.end_side(), range.end()),
            )
            .with_label(words),
        )
    }

    pub(super) fn settle_reveal(&mut self, visible: Option<bool>, cx: &mut Context<Self>) {
        let Some(position) = self.reveal.take() else {
            return;
        };
        if visible != Some(true) {
            self.go_to_line(position, cx);
        }
    }

    pub fn make_room_for(&mut self, site: &Site, cx: &mut Context<Self>) {
        match site {
            Site::Line(pick) => {
                self.open_file(&pick.path, cx);
                self.reveal_selection(pick, cx);
            }
            Site::File(path) => {
                self.open_file(path, cx);
                self.scroll.bring_file_to_top(path, cx);
            }
            // It is last in the strip, under the findings already there.
            Site::Change => self.change_scroll.scroll_to_bottom(),
        }
    }

    /// The diff draws only the rows that are on screen, so a composer whose line
    /// scrolled away is not drawn, and the window lets go of the keyboard it
    /// held.
    pub(super) fn keep_composer_focus(
        &mut self,
        drawn_now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The keyboard is the dialog's. What it left stays as it was, so the
        // first frame without the dialog still gives it back.
        if window.has_active_dialog(cx) {
            return;
        }
        let Drawn {
            drawn: drawn_before,
            held,
        } = self.composer_drawn;
        let Some(view) = self.composer.as_ref().filter(|_| drawn_now) else {
            self.composer_drawn = Drawn { drawn: false, held };
            return;
        };
        let handle = view.input.read(cx).focus_handle(cx);
        if !drawn_before && held {
            handle.focus(window, cx);
        }
        self.composer_drawn = Drawn {
            drawn: true,
            held: handle.is_focused(window),
        };
    }

    pub fn expect_keyboard_in_composer(&mut self) {
        self.composer_drawn.held = true;
    }
}
