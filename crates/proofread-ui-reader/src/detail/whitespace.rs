use super::*;

impl ReviewDetail {
    /// Every file is handed to the diff in both versions beforehand, so this
    /// only exchanges them. The reviewer stays at the same line, or where that is
    /// now folded at the nearest one on show.
    pub fn switch_whitespace(&mut self, cx: &mut Context<Self>) {
        let hide = !self.choices.hide_whitespace;
        self.choices.hide_whitespace = hide;
        cx.emit(DetailAsk {
            review: self.owner.clone(),
            event: DetailEvent::ReadingChoicesChanged,
        });
        self.apply_whitespace(cx);
        cx.notify();
    }

    pub(super) fn choose_whitespace(&mut self, hide: bool, cx: &mut Context<Self>) {
        if self.choices.hide_whitespace != hide {
            self.switch_whitespace(cx);
        }
    }

    pub(super) fn apply_whitespace(&mut self, cx: &mut Context<Self>) {
        let hide = self.choices.hide_whitespace;
        self.highlighter.hide_whitespace(hide);
        // Lines can be worded anew under the names they were found in.
        self.forget_names();
        let top = self.scroll.top_line(cx);
        let (selected, change) = (self.scroll.file(), self.scroll.change());
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let among_all = shown
            .files
            .get(selected)
            .map_or(0, |file| file.count_among_all(change));
        let mut exchanged = Vec::new();
        for (index, file) in shown.files.iter_mut().enumerate() {
            if !file.hide_whitespace(hide) {
                continue;
            }
            let (added, removed) = file.line_counts();
            let entry = shown.entries[index].clone();
            shown.entries[index] = entry.with_lines(added, removed);
            // The end that was seen is that of the other version.
            self.scroll.forget_end(&file.path);
            self.ends_seen.remove(&file.file);
            if let Some(visit) = self.visit.as_mut().filter(|it| it.file == file.file) {
                visit.end_shown = false;
            }
            exchanged.push((index, read_file(file)));
        }
        let Some(file) = shown.files.get(selected).filter(|_| !exchanged.is_empty()) else {
            return;
        };
        let change = file.change_counted(among_all);
        let selected = file.path.clone();
        let top = top
            .filter(|top| top.path().as_ref() == selected)
            .and_then(|top| self.nearest_on_show(&top, cx));
        let kept_open = self.lines_to_keep_open(cx);
        self.scroll.set_kept_open(kept_open);
        self.scroll.exchange_files(exchanged, change, top, cx);
    }
}

/// What a file's heading says of the lines left out of its changes, so a
/// change is never hidden without a word.
pub(super) fn hidden_words(lines: usize) -> Option<String> {
    match lines {
        0 => None,
        1 => Some("Whitespace changes hidden on 1 line".to_owned()),
        lines => Some(format!("Whitespace changes hidden on {lines} lines")),
    }
}
