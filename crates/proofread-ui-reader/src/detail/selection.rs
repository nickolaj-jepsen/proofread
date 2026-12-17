//! Moving the selected line from the keyboard.
//!
//! The diff component can only extend its own selection one way and cannot step
//! onto a removed line or into the next file, so Proofread steps through its own
//! list of a file's lines ([`crate::lines`]) and hands the diff the line it
//! chose. The view scrolls only when the chosen line is not on screen: the line
//! carries a marker that reports whether it was painted, and the step that left
//! it off screen brings it to the top.

use super::*;
use crate::lines::{self, Spot};

/// The identity of the marker on the end of the selection.
pub(super) const CURSOR: &str = "proofread-cursor";

impl ReviewDetail {
    /// Move the selected line `delta` lines through the patch, or, with `extend`,
    /// move the end of the selection and keep its start.
    ///
    /// With nothing selected the first line of the current change is selected.
    /// A step past a file's last line enters the next file with a line to
    /// select; extending stops at the end of the file it started in.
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
        if let Some(next) = lines::step(&held, cursor, delta) {
            self.select_spot(path, next, extend.then_some(range), cx);
            return;
        }
        if extend {
            return;
        }
        // Past the file's last (or before its first) line: the neighbouring
        // file that has a line to select.
        let mut at = index;
        let entered = loop {
            let Some(neighbour) = self.listed_neighbour(at, delta > 0) else {
                return;
            };
            at = neighbour;
            let lines = &self.shown.as_ref().map(|shown| &shown.files[at].lines);
            let spot = lines.and_then(|lines| {
                if delta > 0 {
                    lines::first(lines)
                } else {
                    lines::last(lines)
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

    /// Select `spot` in the file at `path`: alone, or as the new end of a run
    /// that began where `run` began.
    fn select_spot(
        &mut self,
        path: String,
        spot: Spot,
        run: Option<DiffLineRange>,
        cx: &mut Context<Self>,
    ) {
        let side = diff_side(spot.side);
        let range = match run {
            Some(run) => DiffLineRange::new(path.clone(), run.side(), run.start(), spot.line)
                .with_end_side(side),
            None => DiffLineRange::new(path.clone(), side, spot.line, spot.line),
        };
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        let pick = LinePick {
            path,
            side: spot.side,
            line: spot.line,
        };
        self.picked = Some(pick.clone());
        self.reveal_selection(&pick, cx);
    }

    /// Select the one line the reviewer clicked. It is on screen already, so
    /// nothing scrolls.
    ///
    /// With `words` the click is the second or third of a run, which selected
    /// the text under it. The line is still where a finding goes, but it is no
    /// longer shown as selected: copying would take it in place of the words.
    pub(super) fn click_line(
        &mut self,
        position: DiffLinePosition,
        words: bool,
        cx: &mut Context<Self>,
    ) {
        let path = position.path().clone();
        let (side, line) = (position.side(), position.line());
        self.picked = Some(LinePick {
            path: path.to_string(),
            side: side_of(side),
            line,
        });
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

    /// The marker on the end of the selected lines, which says in words what is
    /// selected and reports whether its line was painted.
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
        let waiting = self.waiting_on(&ComposerPlace::Line {
            path: range.path().to_string(),
            side: side_of(range.end_side()),
            line: range.end(),
        });
        let words = if waiting {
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

    /// What the last frame said about the line asked for with
    /// [`Self::reveal_selection`]: on screen, nothing to do; otherwise it goes to
    /// the top of the view.
    pub(super) fn settle_reveal(&mut self, visible: Option<bool>, cx: &mut Context<Self>) {
        let Some(position) = self.reveal.take() else {
            return;
        };
        if visible != Some(true) {
            self.scroll.bring_line_to_top(position, cx);
        }
    }

    /// Put the place a composer is about to open at where the reviewer can see
    /// it. A file that is shown as its header (it is Reviewed) is opened for
    /// it, and keeps its mark.
    pub fn make_room_for(&mut self, site: &Site, cx: &mut Context<Self>) {
        match site {
            Site::Line(pick) => {
                self.scroll.collapse(&pick.path, false, cx);
                self.reveal_selection(pick, cx);
            }
            Site::File(path) => {
                self.scroll.collapse(path, false, cx);
                self.scroll.bring_file_to_top(path, cx);
            }
            Site::Change => {}
        }
    }

    /// The diff draws only the rows that are on screen, so a composer whose line
    /// scrolled away is not drawn, and the window lets go of the keyboard it
    /// held. When it is drawn again with the same words, the keyboard goes back
    /// into it, if that is where the reviewer had left it.
    pub(super) fn keep_composer_focus(
        &mut self,
        drawn_now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Drawn {
            drawn: drawn_before,
            held,
        } = self.composer_drawn;
        let Some(view) = self.composer.as_ref().filter(|_| drawn_now) else {
            // Not drawn: what was true when it last was still is.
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

    /// The keyboard was just put in the composer, which may not be drawn yet.
    pub fn expect_keyboard_in_composer(&mut self) {
        self.composer_drawn.held = true;
    }
}
