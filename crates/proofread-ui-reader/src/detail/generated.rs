use std::collections::HashSet;

use proofread_generated::Generated;

use super::*;

/// Which files show their heading alone until they are opened.
#[derive(Default)]
pub(super) struct PutAway {
    rules: Generated,
    generated: HashSet<FileId>,
    /// Opened by the reviewer or for them, for as long as the review is open.
    opened: HashSet<FileId>,
    /// Those put away when that was last looked at.
    closed: HashSet<FileId>,
}

impl PutAway {
    /// `files` are those of another comparison. What was opened stays so.
    pub(super) fn begin(&mut self, files: &[ShownFile]) {
        self.closed.clear();
        self.sort_out(files);
    }

    pub(super) fn forget_comparison(&mut self) {
        self.closed.clear();
        self.generated.clear();
    }

    pub(super) fn forget_review(&mut self) {
        self.opened.clear();
    }

    pub(super) fn is_generated(&self, file: &FileId) -> bool {
        self.generated.contains(file)
    }

    fn sort_out(&mut self, files: &[ShownFile]) {
        let generated = files.iter().filter(|file| self.rules.includes(&file.path));
        self.generated = generated.map(|file| file.file.clone()).collect();
    }

    fn puts_away(&self, file: &FileId, is_reviewed: bool) -> bool {
        is_reviewed || (self.generated.contains(file) && !self.opened.contains(file))
    }

    /// The files to close and to open, by their places.
    fn changes(
        &mut self,
        files: &[ShownFile],
        is_reviewed: impl Fn(&FileId) -> bool,
    ) -> Vec<(usize, bool)> {
        let is_away = |file: &ShownFile| self.puts_away(&file.file, is_reviewed(&file.file));
        let closed: HashSet<FileId> = files
            .iter()
            .filter(|file| is_away(file))
            .map(|file| file.file.clone())
            .collect();
        let before = std::mem::replace(&mut self.closed, closed);
        let now = |file: &ShownFile| self.closed.contains(&file.file);
        let changes = files.iter().enumerate();
        changes
            .filter(|(_, file)| now(file) != before.contains(&file.file))
            .map(|(index, file)| (index, now(file)))
            .collect()
    }

    fn note(&mut self, file: &FileId, is_open: bool, is_reviewed: bool) {
        if is_open {
            self.opened.insert(file.clone());
        } else {
            self.opened.remove(file);
        }
        if self.puts_away(file, is_reviewed) {
            self.closed.insert(file.clone());
        } else {
            self.closed.remove(file);
        }
    }
}

pub(super) fn label(path: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(format!("proofread-file-generated/{path}"))
        .role(Role::Status)
        .test_support()
        .aria_label("Generated file")
        .flex_shrink_0()
        .text_size(proofread_theme::SMALL)
        .text_color(cx.theme().muted_foreground)
        .child("Generated")
}

impl ReviewDetail {
    /// What counts as generated. The open review follows at once.
    pub fn set_generated(&mut self, rules: Generated, cx: &mut Context<Self>) {
        if self.put_away.rules == rules {
            return;
        }
        self.put_away.rules = rules;
        if let Some(shown) = &self.shown {
            self.put_away.sort_out(&shown.files);
        }
        self.reconcile_collapses(false, cx);
        cx.notify();
    }

    pub(super) fn toggle_collapsed(&mut self, path: &str, cx: &mut Context<Self>) {
        let collapsed = !self.scroll.is_collapsed(path);
        self.diff.update(cx, |diff, cx| {
            diff.set_file_collapsed(path, collapsed, cx);
        });
        self.note_toggled(path, collapsed);
        if collapsed && self.scroll.header_is_pinned(path) {
            self.scroll.bring_file_to_top(path, cx);
        }
        cx.notify();
    }

    pub(super) fn note_toggled(&mut self, path: &str, collapsed: bool) {
        self.scroll.note_toggled(path, collapsed);
        self.note_put_away(path, !collapsed);
    }

    /// For something in the file that the reviewer goes to.
    pub(super) fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.scroll.is_collapsed(path) {
            self.note_put_away(path, true);
            self.scroll.collapse(path, false, cx);
        }
    }

    pub(super) fn go_to_line(&mut self, line: DiffLinePosition, cx: &mut Context<Self>) {
        self.open_file(line.path(), cx);
        self.scroll.bring_line_to_top(line, cx);
    }

    fn note_put_away(&mut self, path: &str, is_open: bool) {
        if let Some(file) = self.file_at_path(path) {
            let is_reviewed = self.is_put_away_as_reviewed(&file);
            self.put_away.note(&file, is_open, is_reviewed);
        }
    }

    fn is_put_away_as_reviewed(&self, file: &FileId) -> bool {
        let view = self.coverage.as_ref().filter(|view| view.mode.is_shown());
        view.and_then(|view| view.marks.get(file))
            .is_some_and(FileMark::is_reviewed)
    }

    /// Whether only its being generated keeps the file closed, so that its
    /// first change is still to be gone to.
    pub(super) fn waits_as_generated(&self, file: &FileId, path: &str) -> bool {
        self.scroll.is_collapsed(path)
            && self.put_away.is_generated(file)
            && !self.is_put_away_as_reviewed(file)
    }

    /// A Reviewed file that is opened by hand stays open until its mark changes,
    /// and a generated one for as long as the review is open.
    pub(super) fn reconcile_collapses(
        &mut self,
        placed_next: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        let mut put_away = std::mem::take(&mut self.put_away);
        let changes = put_away.changes(&shown.files, |file| self.is_put_away_as_reviewed(file));
        self.put_away = put_away;
        self.scroll.collapse_many(&changes, placed_next, cx);
        !changes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> ShownFile {
        ShownFile {
            file: FileId::new(path),
            path: path.to_owned(),
            changes: Vec::new(),
            scopes: Vec::new(),
            unsupported: None,
            summary: None,
            lines: Arc::from(Vec::new()),
            one_sided: false,
            document: DiffFile::unchanged(path, ""),
            moved: Vec::new(),
            whitespace_hidden: 0,
            other: None,
        }
    }

    struct Review {
        put_away: PutAway,
        files: Vec<ShownFile>,
        reviewed: HashSet<FileId>,
    }

    impl Review {
        fn of(paths: &[&str]) -> Self {
            let files: Vec<ShownFile> = paths.iter().map(|path| file(path)).collect();
            let mut put_away = PutAway::default();
            put_away.begin(&files);
            Self {
                put_away,
                files,
                reviewed: HashSet::new(),
            }
        }

        fn changes(&mut self) -> Vec<(usize, bool)> {
            let is_reviewed = |file: &FileId| self.reviewed.contains(file);
            self.put_away.changes(&self.files, is_reviewed)
        }

        fn mark(&mut self, path: &str, is_reviewed: bool) -> Vec<(usize, bool)> {
            if is_reviewed {
                self.reviewed.insert(FileId::new(path));
            } else {
                self.reviewed.remove(&FileId::new(path));
            }
            self.changes()
        }

        fn toggle(&mut self, path: &str, is_open: bool) {
            let file = FileId::new(path);
            let is_reviewed = self.reviewed.contains(&file);
            self.put_away.note(&file, is_open, is_reviewed);
        }

        fn rules(&mut self, lines: &[&str]) -> Vec<(usize, bool)> {
            let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
            self.put_away.rules = Generated::with(&lines);
            self.put_away.sort_out(&self.files);
            self.changes()
        }
    }

    #[test]
    fn a_generated_file_starts_closed_and_stays_as_the_reviewer_leaves_it() {
        let mut review = Review::of(&["Cargo.lock", "src/lib.rs"]);
        assert_eq!(review.changes(), [(0, true)]);
        assert_eq!(review.changes(), [], "once");
        review.toggle("Cargo.lock", true);
        assert_eq!(review.changes(), []);

        // An update shows the files again, all of them open at first.
        review.put_away.forget_comparison();
        review.put_away.begin(&review.files);
        assert_eq!(review.changes(), []);
        review.toggle("Cargo.lock", false);
        review.put_away.begin(&review.files);
        assert_eq!(review.changes(), [(0, true)], "closed again by hand");

        review.toggle("Cargo.lock", true);
        review.put_away.forget_review();
        review.put_away.begin(&review.files);
        assert_eq!(review.changes(), [(0, true)], "another review");
    }

    #[test]
    fn a_mark_closes_a_generated_file_and_taking_it_off_leaves_it_as_it_was() {
        let mut review = Review::of(&["Cargo.lock", "src/lib.rs"]);
        review.changes();
        assert_eq!(review.mark("Cargo.lock", true), [], "closed already");
        assert_eq!(review.mark("Cargo.lock", false), [], "and it stays so");
        review.toggle("Cargo.lock", true);
        assert_eq!(review.mark("Cargo.lock", true), [(0, true)]);
        review.toggle("Cargo.lock", true);
        assert_eq!(review.changes(), [], "open under its mark");
        assert_eq!(review.mark("Cargo.lock", false), [(0, false)]);

        assert_eq!(review.mark("src/lib.rs", true), [(1, true)]);
        assert_eq!(review.mark("src/lib.rs", false), [(1, false)]);
    }

    #[test]
    fn another_list_never_closes_what_was_opened_by_hand() {
        let mut review = Review::of(&["Cargo.lock", "a.snap", "b.snap"]);
        review.changes();
        assert_eq!(review.rules(&["*.snap"]), [(1, true), (2, true)]);
        review.toggle("a.snap", true);
        assert_eq!(review.rules(&["!*.lock"]), [(0, false), (2, false)]);
        assert_eq!(review.rules(&["*.snap"]), [(0, true), (2, true)]);
        assert!(review.put_away.is_generated(&FileId::new("a.snap")));
    }
}
