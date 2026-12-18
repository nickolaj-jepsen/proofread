use super::*;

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
    /// What is shown reaches no further than the old count, so the comparison
    /// is prepared again, and the old one stays until that is done.
    pub fn set_context_lines(&mut self, lines: Option<usize>, cx: &mut Context<Self>) {
        if self.tools.context_lines() == lines {
            return;
        }
        self.tools.set_context_lines(lines);
        self.widen(cx);
    }

    pub(super) fn widen(&mut self, cx: &mut Context<Self>) {
        self.widening = None;
        if self.diff.read(cx).context_lines() == self.tools.context_lines() {
            return;
        }
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        let tools = Arc::clone(&self.tools);
        self.widening = Some(cx.spawn(async move |this, cx| {
            let (comparison, prepared) = cx
                .background_spawn(async move {
                    let prepared = ComparisonPresentation::prepare(&comparison, &tools);
                    (comparison, prepared)
                })
                .await;
            this.update(cx, |this, cx| {
                let Ok(prepared) = prepared else {
                    return;
                };
                if this.comparison.as_ref() == Some(&comparison)
                    && prepared.context() == this.tools.context_lines()
                {
                    this.show_widened(prepared, cx);
                } else {
                    // A file's text arrived in the meantime.
                    this.widen(cx);
                }
            })
            .ok();
        }));
    }

    /// Only the unchanged lines differ: the reviewer stays at the same line, or
    /// where that is now folded at the nearest one on show.
    fn show_widened(&mut self, prepared: ComparisonPresentation, cx: &mut Context<Self>) {
        let top = self.scroll.top_line(cx);
        self.highlighter.replace(prepared.placements());
        let hide = self.choices.hide_whitespace;
        self.highlighter.hide_whitespace(hide);
        self.diff.update(cx, |diff, cx| {
            diff.set_context_lines(prepared.context(), cx);
        });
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
        let file = self
            .shown
            .as_ref()?
            .files
            .get(self.scroll.index_of(&path)?)?;
        if self.scroll.is_collapsed(&path) {
            return None;
        }
        let on_show = crate::lines::shown(&file.lines, Folding::of(self.diff.read(cx)));
        let from = Spot {
            side: side_of(line.side()),
            line: line.line(),
        };
        let spot = crate::lines::nearest_shown(&file.lines, &on_show, from)?;
        Some(DiffLinePosition::new(path, diff_side(spot.side), spot.line))
    }

    /// The folded lines with a card or the open composer on them.
    pub(super) fn lines_to_keep_open(&self, cx: &App) -> Vec<DiffLinePosition> {
        let mut lines = self.folded_cards(cx);
        if let Some(Site::Line(pick)) = self.composer.as_ref().map(|view| &view.site) {
            lines.extend(self.folded_among(&[(pick.path.clone(), pick.side, pick.line)], cx));
        }
        lines
    }
}
