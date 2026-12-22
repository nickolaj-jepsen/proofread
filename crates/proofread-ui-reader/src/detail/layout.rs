use super::*;
use crate::lines::Spot;

impl ReviewDetail {
    /// Whether a long line takes several rows instead of scrolling sideways.
    pub fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.wrap = wrap;
            cx.notify();
        }
    }

    /// How many unchanged lines are shown around a change; `None` is all.
    ///
    /// What is shown stays until the comparison is prepared for the new count.
    pub fn set_context_lines(&mut self, lines: Option<usize>, cx: &mut Context<Self>) {
        if self.tools.context_lines() == lines {
            return;
        }
        self.tools.set_context_lines(lines);
        self.widen(cx);
    }

    /// Prepares the comparison again where it stops short of a line to be drawn
    /// or was prepared for another count of unchanged lines. A file is cut a
    /// little after its last change, and what is on a line past that would not
    /// be drawn at all.
    pub(super) fn widen(&mut self, cx: &mut Context<Self>) {
        self.widening = None;
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        let reach = self.wanted_reach();
        let reaches = self.reached.as_ref().is_some_and(|reached| {
            reached.context() == reach.context()
                && (reached.includes(&reach) || !self.stops_short())
        });
        if self.shown.is_none() || reaches {
            return;
        }
        let tools = Arc::clone(&self.tools);
        self.widening = Some(cx.spawn(async move |this, cx| {
            let (comparison, prepared) = cx
                .background_spawn(async move {
                    let prepared = ComparisonPresentation::reaching(&comparison, &tools, reach);
                    (comparison, prepared)
                })
                .await;
            this.update(cx, |this, cx| {
                let Ok(prepared) = prepared else {
                    return;
                };
                if this.comparison.as_ref() == Some(&comparison)
                    && prepared.reach().context() == this.tools.context_lines()
                {
                    this.show_widened(prepared, cx);
                    this.land_where_asked(cx);
                }
                // A file's text or a card arrived in the meantime.
                this.widen(cx);
            })
            .ok();
        }));
    }

    /// The count of unchanged lines, and every line with something on it.
    pub(super) fn wanted_reach(&self) -> Reach {
        let mut reach = Reach::around(self.tools.context_lines());
        for (path, side, line) in self.lines_in_use() {
            if let Some(file) = self.shown_at(&path) {
                reach.include(&file.file, side, line);
            }
        }
        reach
    }

    /// Whether something is on a line that a file is cut before.
    fn stops_short(&self) -> bool {
        self.lines_in_use().iter().any(|(path, side, line)| {
            self.shown_at(path).is_some_and(|file| {
                !file.lines.is_empty()
                    && !file.lines.iter().any(|held| held.on(*side) == Some(*line))
            })
        })
    }

    pub(super) fn shown_at(&self, path: &str) -> Option<&ShownFile> {
        let index = self.scroll.index_of(path)?;
        self.shown.as_ref()?.files.get(index)
    }

    /// The lines with a finding, a thread, a waiting draft, the open composer or
    /// the card about a name on them, and the one that was gone to.
    fn lines_in_use(&self) -> Vec<(String, Side, usize)> {
        let mut lines: Vec<(String, Side, usize)> = self
            .line_findings()
            .iter()
            .filter_map(|finding| match finding.shown() {
                Shown::Line(file, line) => Some((file.path().to_owned(), line.side(), line.line())),
                _ => None,
            })
            .collect();
        lines.extend(
            self.threads
                .iter()
                .flatten()
                .filter_map(|thread| match &thread.placement {
                    Placement::Line {
                        path, side, line, ..
                    } => Some((path.clone(), *side, *line)),
                    _ => None,
                }),
        );
        lines.extend(self.waiting.iter().filter_map(|place| match place {
            ComposerPlace::Line {
                path, side, line, ..
            } => Some((path.clone(), *side, *line)),
            _ => None,
        }));
        if let Some(Site::Line(pick)) = self.composer.as_ref().map(|view| &view.site) {
            lines.push((pick.path.clone(), pick.side, pick.line));
        }
        lines.extend(self.definition.line());
        lines.extend(self.revealed.as_ref().map(|line| {
            let side = side_of(line.side());
            (line.path().to_string(), side, line.line())
        }));
        lines
    }

    /// Only the unchanged lines differ: the reviewer stays at the same line, or
    /// where that is now folded at the nearest one on show.
    fn show_widened(&mut self, prepared: ComparisonPresentation, cx: &mut Context<Self>) {
        let top = self.scroll.top_line(cx);
        self.highlighter.replace(prepared.placements());
        let hide = self.choices.hide_whitespace;
        self.highlighter.hide_whitespace(hide);
        self.diff.update(cx, |diff, cx| {
            diff.set_context_lines(prepared.reach().context(), cx);
        });
        self.reached = Some(prepared.reach().clone());
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let mut exchanged = Vec::new();
        for (index, (file, mut widened)) in shown.files.iter_mut().zip(prepared.shown()).enumerate()
        {
            widened.hide_whitespace(hide);
            *file = widened;
            exchanged.push((index, read_file(file)));
        }
        let top = top.and_then(|top| self.nearest_on_show(&top, cx));
        let kept_open = self.lines_to_keep_open(cx);
        self.scroll.set_kept_open(kept_open);
        let change = self.scroll.change();
        self.scroll.exchange_files(exchanged, change, top, cx);
        cx.notify();
    }

    /// This line, or the nearest one to it that the diff does not fold: the
    /// diff would open a fold to scroll to a line in it.
    pub(super) fn nearest_on_show(
        &self,
        line: &DiffLinePosition,
        cx: &App,
    ) -> Option<DiffLinePosition> {
        let path = line.path().to_string();
        let index = self.scroll.index_of(&path)?;
        let file = self.shown.as_ref()?.files.get(index)?;
        if self.scroll.is_collapsed(&path) {
            return None;
        }
        let folding = Folding::of(self.diff.read(cx));
        let drawn = self.drawn.file(index, file, folding);
        let from = Spot {
            side: side_of(line.side()),
            line: line.line(),
        };
        let spot = crate::lines::nearest_shown(&file.lines, &drawn.shown, from)?;
        Some(DiffLinePosition::new(path, diff_side(spot.side), spot.line))
    }

    /// The lines in use that the diff folds by default: what is on a folded line
    /// is not drawn, so its fold is opened.
    pub(super) fn lines_to_keep_open(&self, cx: &App) -> Vec<DiffLinePosition> {
        let on_lines = self.lines_in_use();
        let Some(shown) = self.shown.as_ref().filter(|_| !on_lines.is_empty()) else {
            return Vec::new();
        };
        let folding = Folding::of(self.diff.read(cx));
        let mut folded = Vec::new();
        for (index, file) in shown.files.iter().enumerate() {
            let here: Vec<_> = on_lines
                .iter()
                .filter(|(path, ..)| *path == file.path)
                .collect();
            if here.is_empty() {
                continue;
            }
            let drawn = self.drawn.file(index, file, folding);
            for (path, side, line) in here {
                let at = file
                    .lines
                    .iter()
                    .position(|patch_line| patch_line.on(*side) == Some(*line));
                if at.is_some_and(|at| !drawn.shown[at]) {
                    folded.push(DiffLinePosition::new(path.clone(), diff_side(*side), *line));
                }
            }
        }
        folded
    }

    /// Called whenever a line came into use or stopped being.
    pub(super) fn keep_lines_in_use_drawn(&mut self, cx: &mut Context<Self>) {
        let folded = self.lines_to_keep_open(cx);
        self.scroll.keep_open(folded, cx);
        self.widen(cx);
    }
}
