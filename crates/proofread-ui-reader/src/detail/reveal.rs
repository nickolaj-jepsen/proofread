use super::*;

/// A line that the diff is being prepared further for.
pub(super) struct GoingTo {
    line: DiffLinePosition,
    /// What was at the top once the file was on screen. Something else there
    /// means that the reviewer has gone on reading.
    top: Option<scroll::TopLines>,
}

impl ReviewDetail {
    /// Goes to a line of a changed file, opening what it is folded in. Past the
    /// end of what the diff holds, the file is on screen at once and the line
    /// once the diff has been prepared that far. `false` when there is no such
    /// line to show.
    pub fn reveal_line(
        &mut self,
        path: &str,
        side: Side,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((file, is_held)) = self.line_in_diff(path, side, line) else {
            return false;
        };
        if !self.select_file(&file, cx) {
            return false;
        }
        self.open_file(path, cx);
        let line = DiffLinePosition::new(path.to_owned(), diff_side(side), line);
        self.leave_line_for(Some(&line));
        self.revealed = Some(line.clone());
        self.keep_lines_in_use_drawn(cx);
        self.focus_diff(window, cx);
        if is_held {
            self.land_on(line, cx);
        } else {
            self.going_to = Some(GoingTo { line, top: None });
        }
        true
    }

    /// Whether [`Self::reveal_line`] can go to it.
    pub fn has_line(&self, path: &str, side: Side, line: usize) -> bool {
        self.line_in_diff(path, side, line).is_some()
    }

    /// The file, and whether the diff holds the line already.
    fn line_in_diff(&self, path: &str, side: Side, line: usize) -> Option<(FileId, bool)> {
        let shown = self.shown_at(path)?;
        if shown.unsupported.is_some() || shown.lines.is_empty() {
            return None;
        }
        let is_held = shown.lines.iter().any(|held| held.on(side) == Some(line));
        let is_there = || {
            let text = self.text_of(&shown.file, side);
            line > 0 && text.is_some_and(|text| text.lines().nth(line - 1).is_some())
        };
        (is_held || is_there()).then(|| (shown.file.clone(), is_held))
    }

    /// Whether the diff has this line of a file as a changed one.
    pub fn changes_line(&self, path: &str, side: Side, line: usize) -> bool {
        self.shown_at(path).is_some_and(|file| {
            { file.lines.iter() }.any(|held| held.is_changed() && held.on(side) == Some(line))
        })
    }

    fn land_on(&mut self, line: DiffLinePosition, cx: &mut Context<Self>) {
        self.select_line(&line, cx);
        self.go_to_line(line, cx);
        cx.notify();
    }

    pub(super) fn land_where_asked(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.going_to.take().map(|going| going.line) else {
            return;
        };
        let is_held = self.shown_at(line.path()).is_some_and(|file| {
            let side = side_of(line.side());
            { file.lines.iter() }.any(|held| held.on(side) == Some(line.line()))
        });
        if is_held {
            self.land_on(line, cx);
        }
    }

    pub(super) fn give_up_when_read_on(&mut self, cx: &App) {
        let now = self.scroll.top_lines(cx);
        self.going_to.take_if(|going| match &going.top {
            Some(top) => *top != now,
            None => {
                going.top = Some(now);
                false
            }
        });
    }
}
