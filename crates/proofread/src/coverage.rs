use proofread_coverage::{
    ChangeIdentity, CoverageError, CoverageMode, CoverageSource, Difference, FileCoverage,
    MAX_MARKS, ReviewCoverage, Reviewed,
};
use proofread_review::{ComparisonId, FileId, ReviewKey};
use proofread_review_store::CoverageStore as MarkStore;
use proofread_ui_reader::coverage::{CoverageNotice, CoverageView, FileMark, Progress};

use crate::review_files;
use crate::scope::ReviewScope;
use crate::state::StateStore;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CoverageStore {
    marks: MarkStore,
}

impl CoverageStore {
    pub(crate) fn beside(state: &StateStore) -> Self {
        Self {
            marks: MarkStore::new(review_files::beside(state, MarkStore::DIRECTORY)),
        }
    }

    pub(crate) fn load(&self, key: &ReviewKey) -> ReviewCoverage {
        self.marks.load(key)
    }

    pub(crate) fn save(&self, record: &ReviewCoverage) -> std::io::Result<()> {
        self.marks.save(record)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarkTally {
    pub(crate) recorded: usize,
    pub(crate) present: usize,
    pub(crate) off: usize,
    pub(crate) full: usize,
    pub(crate) unknown: usize,
    pub(crate) not_saved: usize,
    pub(crate) held: usize,
    pub(crate) recorded_files: Vec<FileId>,
    pub(crate) held_files: Vec<FileId>,
}

pub(crate) struct Coverage {
    store: Option<CoverageStore>,
    mode: CoverageMode,
    scope: Option<ReviewScope>,
    record: Option<ReviewCoverage>,
    comparison: Option<ComparisonId>,
    changes: Vec<(FileId, ChangeIdentity)>,
    notice: Option<CoverageNotice>,
    whole: Option<Whole>,
}

/// The marks of the review that the comparison on screen is a part of. The
/// part has marks of its own, and a file whose change is the same in both has
/// the same mark in both.
struct Whole {
    comparison: ComparisonId,
    record: ReviewCoverage,
    changes: Vec<(FileId, ChangeIdentity)>,
}

impl Whole {
    fn has(&self, file: &FileId, change: &ChangeIdentity) -> bool {
        self.changes
            .iter()
            .any(|(held, own)| held == file && own.covers(change))
    }
}

fn changes_of(comparison: &proofread_review::Comparison) -> Vec<(FileId, ChangeIdentity)> {
    comparison
        .files()
        .iter()
        .map(|file| (file.id().clone(), ChangeIdentity::of(file)))
        .collect()
}

impl Default for Coverage {
    fn default() -> Self {
        Self::with_store(None, CoverageMode::default())
    }
}

impl Coverage {
    pub(crate) fn store(&self) -> Option<CoverageStore> {
        self.store.clone()
    }

    pub(crate) fn with_store(store: Option<CoverageStore>, mode: CoverageMode) -> Self {
        Self {
            store,
            mode,
            scope: None,
            record: None,
            comparison: None,
            changes: Vec::new(),
            notice: None,
            whole: None,
        }
    }

    pub(crate) fn mode(&self) -> CoverageMode {
        self.mode
    }

    /// Returns whether the mode is another one now.
    pub(crate) fn set_mode(&mut self, mode: CoverageMode) -> bool {
        std::mem::replace(&mut self.mode, mode) != mode
    }

    pub(crate) fn say_about(&mut self, file: FileId, notice: impl Into<String>) {
        self.say_at_end(file, notice, None);
    }

    pub(crate) fn say_at_end(
        &mut self,
        file: FileId,
        notice: impl Into<String>,
        first_unreviewed: Option<FileId>,
    ) {
        self.notice = Some(CoverageNotice::File {
            file,
            message: notice.into(),
            first_unreviewed,
        });
    }

    #[cfg(test)]
    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn comparison(&self) -> Option<&ComparisonId> {
        self.comparison.as_ref()
    }

    pub(crate) fn follow(&mut self, scope: Option<ReviewScope>) -> bool {
        let same = match (&self.scope, &scope) {
            (Some(open), Some(wanted)) => open.key == wanted.key,
            (None, None) => true,
            _ => false,
        };
        if same {
            self.scope = scope;
            return false;
        }
        self.notice = None;
        self.comparison = None;
        self.changes.clear();
        self.whole = None;
        self.record = scope.as_ref().map(|scope| match &self.store {
            Some(store) => store.load(&scope.key),
            None => ReviewCoverage::new(scope.key.source().clone(), scope.key.review().clone()),
        });
        self.scope = scope;
        true
    }

    pub(crate) fn learn(&mut self, comparison: Option<&proofread_review::Comparison>) -> bool {
        let id = comparison.map(|comparison| comparison.id().clone());
        if self.comparison == id {
            return false;
        }
        self.changes = comparison.map(changes_of).unwrap_or_default();
        self.comparison = id;
        self.whole = None;
        true
    }

    /// Names the review the comparison on screen is a part of, once that is
    /// learned, and takes over the marks of the changes they share. A mark that
    /// was taken off the whole review since is taken off the part as well.
    pub(crate) fn within(&mut self, whole: Option<(&ReviewKey, &proofread_review::Comparison)>) {
        let Some((key, comparison)) = whole else {
            self.whole = None;
            return;
        };
        if self
            .whole
            .as_ref()
            .is_some_and(|held| held.record.key() == *key && held.comparison == *comparison.id())
        {
            return;
        }
        let record = match &self.store {
            Some(store) => store.load(key),
            None => ReviewCoverage::new(key.source().clone(), key.review().clone()),
        };
        let whole = Whole {
            comparison: comparison.id().clone(),
            record,
            changes: changes_of(comparison),
        };
        if let Some(part) = self.record.as_mut() {
            for (file, change) in &self.changes {
                if !whole.has(file, change) {
                    continue;
                }
                if let FileCoverage::Reviewed(mark) = whole.record.coverage_of(file, change) {
                    part.allow(file, change);
                    let _ = part.mark(
                        self.mode,
                        file.clone(),
                        change.clone(),
                        mark.source().clone(),
                        mark.at(),
                    );
                } else if let Some(hold) = whole.record.hold_of(file, change)
                    && let FileCoverage::Reviewed(mark) = part.coverage_of(file, change)
                    && mark.at() <= hold.at()
                {
                    let _ = part.unmark(self.mode, file, change);
                    part.hold(file.clone(), change.clone(), hold.at());
                }
            }
        }
        self.whole = Some(whole);
    }

    /// Gives the whole review the marks `part` has on the changes they share,
    /// and takes off the ones it no longer has.
    fn pass_on(&mut self, part: &ReviewCoverage) {
        let Some(whole) = self.whole.as_mut() else {
            return;
        };
        let mut next = whole.record.clone();
        for (file, change) in &self.changes {
            if !whole.has(file, change) {
                continue;
            }
            let marked = matches!(next.coverage_of(file, change), FileCoverage::Reviewed(_));
            match part.coverage_of(file, change) {
                FileCoverage::Reviewed(mark) if !marked => {
                    let _ = next.mark(
                        self.mode,
                        file.clone(),
                        change.clone(),
                        mark.source().clone(),
                        mark.at(),
                    );
                }
                FileCoverage::Reviewed(_) => {}
                _ if marked => {
                    let _ = next.unmark(self.mode, file, change);
                    if let Some(hold) = part.hold_of(file, change) {
                        next.hold(file.clone(), change.clone(), hold.at());
                    }
                }
                _ => {}
            }
        }
        if next == whole.record {
            return;
        }
        if self
            .store
            .as_ref()
            .is_none_or(|store| store.save(&next).is_ok())
        {
            whole.record = next;
        }
    }

    pub(crate) fn has_review(&self) -> bool {
        self.record.is_some() && !self.changes.is_empty()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.mode.is_shown() && self.has_review()
    }

    pub(crate) fn view(&self) -> Option<CoverageView> {
        if !self.has_review() {
            return None;
        }
        let marks = self
            .changes
            .iter()
            .filter_map(|(file, _)| self.mark_of(file).map(|mark| (file.clone(), mark)))
            .collect();
        let held = self
            .changes
            .iter()
            .filter(|(file, change)| {
                self.record.as_ref().is_some_and(|record| {
                    record.is_held(file, change)
                        && !matches!(record.coverage_of(file, change), FileCoverage::Reviewed(_))
                })
            })
            .map(|(file, _)| file.clone())
            .collect();
        Some(CoverageView {
            mode: self.mode,
            marks,
            held,
            progress: self.progress(),
            notice: self.notice.clone(),
            review: self.scope.as_ref().map(|scope| scope.key.clone()),
        })
    }

    fn change_of(&self, file: &FileId) -> Option<&ChangeIdentity> {
        self.changes
            .iter()
            .find(|(held, _)| held == file)
            .map(|(_, change)| change)
    }

    pub(crate) fn mark_of(&self, file: &FileId) -> Option<FileMark> {
        if !self.mode.is_shown() {
            return None;
        }
        let record = self.record.as_ref()?;
        let change = self.change_of(file)?;
        let describe = |mark: &Reviewed| {
            (
                mark.source().who(),
                proofread_clock::describe_time(mark.at()),
            )
        };
        Some(match record.coverage_of(file, change) {
            FileCoverage::Unreviewed => FileMark::Unreviewed,
            FileCoverage::Reviewed(mark) => {
                let (who, when) = describe(mark);
                FileMark::Reviewed {
                    who,
                    when,
                    automatic: *mark.source() == CoverageSource::Automatic,
                    plugin: match mark.source() {
                        CoverageSource::Plugin { title, .. } => Some(title.clone()),
                        _ => None,
                    },
                }
            }
            FileCoverage::Earlier(mark) => {
                let (who, when) = describe(mark);
                FileMark::Earlier {
                    who,
                    when,
                    why: mark
                        .change()
                        .difference_to(change)
                        .unwrap_or(Difference::Mode),
                }
            }
        })
    }

    pub(crate) fn progress(&self) -> Option<Progress> {
        self.progress_of(self.record.as_ref()?, &self.changes)
    }

    /// The progress of the whole review, whatever part of it is on screen.
    pub(crate) fn whole_progress(&self) -> Option<Progress> {
        match &self.whole {
            Some(whole) => self.progress_of(&whole.record, &whole.changes),
            None => self.progress(),
        }
    }

    fn progress_of(
        &self,
        record: &ReviewCoverage,
        changes: &[(FileId, ChangeIdentity)],
    ) -> Option<Progress> {
        if !self.mode.is_shown() || changes.is_empty() {
            return None;
        }
        let changes = || changes.iter().map(|(file, change)| (file, change));
        let (reviewed, by) = record.total(changes());
        Some(Progress {
            reviewed,
            files: changes().count(),
            by,
            needs_look: record.needing_another_look(changes()),
        })
    }

    pub(crate) fn needing_another_look(&self) -> Option<usize> {
        self.progress().map(|progress| progress.needs_look)
    }

    pub(crate) fn covered_files_leaving(&self, next: &proofread_review::Comparison) -> usize {
        let Some(record) = &self.record else {
            return 0;
        };
        let next_changes: Vec<ChangeIdentity> =
            next.files().iter().map(ChangeIdentity::of).collect();
        self.changes
            .iter()
            .filter(|(file, change)| {
                matches!(record.coverage_of(file, change), FileCoverage::Reviewed(_))
            })
            .filter(|(file, change)| {
                next.file(file).is_none()
                    && !next_changes.iter().any(|now| now.shares_path_with(change))
            })
            .count()
    }

    pub(crate) fn mark(
        &mut self,
        file: &FileId,
        source: CoverageSource,
    ) -> Result<bool, CoverageError> {
        let Some(change) = self.change_of(file).cloned() else {
            return Ok(false);
        };
        self.mark_change(file, change, source)
    }

    pub(crate) fn mark_many(&mut self, files: &[FileId], source: &CoverageSource) -> MarkTally {
        let mut tally = MarkTally::default();
        if !self.mode.collects() {
            tally.off = files.len();
            return tally;
        }
        let Some(record) = self.record.as_ref() else {
            tally.unknown = files.len();
            return tally;
        };
        let mut next = record.clone();
        for file in files {
            let Some(change) = self.change_of(file).cloned() else {
                tally.unknown += 1;
                continue;
            };
            // A mark refused for want of room has let go of the file's hold.
            let refused = (next.marks().len() >= MAX_MARKS).then(|| next.clone());
            match next.mark(
                self.mode,
                file.clone(),
                change,
                source.clone(),
                proofread_clock::now(),
            ) {
                Ok(true) => {
                    tally.recorded += 1;
                    tally.recorded_files.push(file.clone());
                }
                Ok(false) => tally.present += 1,
                Err(CoverageError::Off) => tally.off += 1,
                Err(CoverageError::Held) => {
                    tally.held += 1;
                    tally.held_files.push(file.clone());
                }
                Err(_) => {
                    tally.full += 1;
                    if let Some(before) = refused {
                        next = before;
                    }
                }
            }
        }
        if tally.recorded == 0 || self.keep(&next) {
            self.record = Some(next);
        } else {
            tally.not_saved = tally.recorded;
            tally.recorded = 0;
            tally.recorded_files.clear();
        }
        tally
    }

    pub(crate) fn mark_in(
        &mut self,
        review: &ReviewKey,
        file: &FileId,
        change: ChangeIdentity,
        source: CoverageSource,
    ) -> bool {
        let open = self
            .scope
            .as_ref()
            .is_some_and(|scope| scope.key == *review);
        if open {
            return matches!(self.mark_change(file, change, source), Ok(true));
        }
        if let Some(store) = &self.store {
            let mut record = store.load(review);
            if matches!(
                record.mark(
                    self.mode,
                    file.clone(),
                    change,
                    source,
                    proofread_clock::now()
                ),
                Ok(true)
            ) {
                // Not kept is not said: the reviewer is elsewhere, and what was
                // never shown as marked is not lost.
                let _ = store.save(&record);
            }
        }
        false
    }

    fn mark_change(
        &mut self,
        file: &FileId,
        change: ChangeIdentity,
        source: CoverageSource,
    ) -> Result<bool, CoverageError> {
        let Some(record) = self.record.as_mut() else {
            return Ok(false);
        };
        let mut next = record.clone();
        let added = next.mark(
            self.mode,
            file.clone(),
            change,
            source,
            proofread_clock::now(),
        )?;
        if added && !self.keep(&next) {
            return Ok(false);
        }
        self.record = Some(next);
        Ok(added)
    }

    pub(crate) fn unmark(&mut self, file: &FileId) -> Result<bool, CoverageError> {
        let Some(change) = self.change_of(file).cloned() else {
            return Ok(false);
        };
        let Some(record) = self.record.as_ref() else {
            return Ok(false);
        };
        let mut next = record.clone();
        let removed = next
            .unmark_by_reviewer(self.mode, file, &change, proofread_clock::now())?
            .is_some();
        if removed && !self.keep(&next) {
            return Ok(false);
        }
        self.record = Some(next);
        Ok(removed)
    }

    /// The files whose mark was taken off, in one save: all of them or none.
    pub(crate) fn unmark_many(&mut self, files: &[FileId]) -> Vec<FileId> {
        let Some(record) = self.record.as_ref() else {
            return Vec::new();
        };
        let mut next = record.clone();
        let unmarked: Vec<FileId> = files
            .iter()
            .filter(|file| {
                self.change_of(file).is_some_and(|change| {
                    matches!(
                        next.unmark_by_reviewer(self.mode, file, change, proofread_clock::now()),
                        Ok(Some(_))
                    )
                })
            })
            .cloned()
            .collect();
        if unmarked.is_empty() || !self.keep(&next) {
            return Vec::new();
        }
        self.record = Some(next);
        unmarked
    }

    pub(crate) fn allow(&mut self, file: &FileId) -> bool {
        let Some(change) = self.change_of(file).cloned() else {
            return false;
        };
        let Some(record) = self.record.as_ref() else {
            return false;
        };
        let mut next = record.clone();
        if !next.allow(file, &change) {
            return false;
        }
        if !self.keep(&next) {
            return false;
        }
        self.record = Some(next);
        true
    }

    pub(crate) fn record(&self) -> Option<&ReviewCoverage> {
        self.record.as_ref()
    }

    pub(crate) fn whole_record(&self) -> Option<&ReviewCoverage> {
        match &self.whole {
            Some(whole) => Some(&whole.record),
            None => self.record(),
        }
    }

    pub(crate) fn change_on_screen(&self, file: &FileId) -> Option<&ChangeIdentity> {
        self.change_of(file)
    }

    pub(crate) fn remove_run_marks(
        &mut self,
        files: &[FileId],
        plugin: &str,
        run: u64,
    ) -> Option<Vec<FileId>> {
        let record = self.record.as_ref()?;
        let mut next = record.clone();
        let removed: Vec<FileId> = files
            .iter()
            .filter(|file| next.remove_plugin_mark(file, plugin, run).is_some())
            .cloned()
            .collect();
        if removed.is_empty() {
            return Some(removed);
        }
        if !self.keep(&next) {
            return None;
        }
        self.record = Some(next);
        Some(removed)
    }

    fn keep(&mut self, record: &ReviewCoverage) -> bool {
        self.notice = None;
        let saved = match &self.store {
            Some(store) => store.save(record),
            None => Ok(()),
        };
        match saved {
            Ok(()) => {
                self.pass_on(record);
                true
            }
            Err(_) => {
                self.notice = Some(CoverageNotice::Review(
                    "Coverage could not be saved on this device, so nothing was changed. \
                     Try again."
                        .to_owned(),
                ));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store(dir: &TempDir) -> CoverageStore {
        CoverageStore::beside(&StateStore::at(dir.path().join("workspace.json")))
    }

    #[test]
    fn a_review_is_saved_at_the_literal_path_earlier_builds_used() {
        let dir = TempDir::new().unwrap();
        let record = ReviewCoverage::new(
            proofread_review::ReviewSourceId::new("git/repo"),
            proofread_review::ReviewId::new("main..two"),
        );
        store(&dir).save(&record).unwrap();
        let names = std::fs::read_dir(dir.path().join("coverage"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                dir.path()
                    .join("coverage/989beb5857cfc30ecc2f4bef0619dec3.json")
            ]
        );
    }

    fn shown(files: usize) -> proofread_review::Comparison {
        use proofread_review::{ChangedFile, Content, FileSide, Snapshot, SnapshotId};
        proofread_review::Comparison::new(
            ComparisonId::new("main..topic"),
            Snapshot::new(SnapshotId::new("a"), "main"),
            Snapshot::new(SnapshotId::new("b"), "topic"),
            (0..files).map(|number| {
                let path = format!("{number}.txt");
                ChangedFile::new(
                    FileId::new(path.as_str()),
                    FileSide::present(&path, Content::text("old")),
                    FileSide::present(&path, Content::text(format!("new {number}"))),
                )
            }),
        )
    }

    fn reading(dir: &TempDir, comparison: &proofread_review::Comparison) -> Coverage {
        let mut coverage = Coverage::with_store(Some(store(dir)), CoverageMode::default());
        coverage.follow(Some(ReviewScope {
            key: ReviewKey::new(
                proofread_review::ReviewSourceId::new("git/repo"),
                proofread_review::ReviewId::new("main..topic"),
            ),
            base_revision: "a".to_owned(),
            head_revision: "b".to_owned(),
        }));
        coverage.learn(Some(comparison));
        coverage
    }

    #[test]
    fn a_part_and_the_whole_review_share_the_marks_of_the_changes_they_share() {
        let dir = TempDir::new().unwrap();
        let (whole, part) = (shown(3), shown(2));
        let key = |review: &str| {
            ReviewKey::new(
                proofread_review::ReviewSourceId::new("git/repo"),
                proofread_review::ReviewId::new(review),
            )
        };
        let own = key("main..topic");
        let file = |number: usize| FileId::new(format!("{number}.txt"));
        let narrowed = || {
            let mut coverage = reading(&dir, &whole);
            coverage.follow(Some(ReviewScope {
                key: key("one..two"),
                base_revision: "one".to_owned(),
                head_revision: "two".to_owned(),
            }));
            coverage.learn(Some(&part));
            coverage.within(Some((&own, &whole)));
            coverage
        };
        let marked = |coverage: &Coverage, number| {
            matches!(
                coverage.mark_of(&file(number)),
                Some(FileMark::Reviewed { .. })
            )
        };

        let mut on_part = narrowed();
        on_part.mark(&file(0), CoverageSource::Reviewer).unwrap();
        let progress = on_part.whole_progress().unwrap();
        assert_eq!((progress.reviewed, progress.files), (1, 3));

        let mut on_whole = reading(&dir, &whole);
        assert!(marked(&on_whole, 0), "marked on the part");
        on_whole.unmark(&file(0)).unwrap();
        on_whole.mark(&file(1), CoverageSource::Reviewer).unwrap();

        let mut on_part = narrowed();
        assert!(!marked(&on_part, 0), "taken off the whole review since");
        assert!(marked(&on_part, 1));
        on_part.unmark(&file(1)).unwrap();
        on_part.mark(&file(1), CoverageSource::Reviewer).unwrap();
        let on_whole = reading(&dir, &whole);
        assert_eq!((marked(&on_whole, 0), marked(&on_whole, 1)), (false, true));
    }

    /// What a record says, without the second each thing was said in.
    fn said(record: &ReviewCoverage) -> (Vec<(FileId, CoverageSource)>, Vec<FileId>) {
        (
            record
                .marks()
                .iter()
                .map(|mark| (mark.file().clone(), mark.source().clone()))
                .collect(),
            record
                .holds()
                .iter()
                .map(|hold| hold.file().clone())
                .collect(),
        )
    }

    #[test]
    fn marking_files_together_says_what_marking_them_one_by_one_does() {
        const FILES: usize = 8;
        let comparison = shown(FILES);
        let (one, many) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let mut one_by_one = reading(&one, &comparison);
        let mut together = reading(&many, &comparison);
        let plugin = CoverageSource::Plugin {
            plugin: "checks".to_owned(),
            title: "Checks".to_owned(),
            run: 1,
        };
        let mut seed = 11_u64;
        let mut next = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        for round in 0..300 {
            // One more than there are: a file the comparison does not have.
            let files: Vec<FileId> = (0..=FILES)
                .filter(|_| next(2) == 0)
                .map(|number| FileId::new(format!("{number}.txt")))
                .collect();
            match next(3) {
                0 => {
                    let unmarked: Vec<FileId> = files
                        .iter()
                        .filter(|file| one_by_one.unmark(file) == Ok(true))
                        .cloned()
                        .collect();
                    assert_eq!(together.unmark_many(&files), unmarked, "round {round}");
                }
                kind => {
                    let source = if kind == 1 {
                        &CoverageSource::Reviewer
                    } else {
                        &plugin
                    };
                    for file in &files {
                        let _ = one_by_one.mark(file, source.clone());
                    }
                    together.mark_many(&files, source);
                }
            }
            let key = one_by_one.record().unwrap().key();
            assert_eq!(
                said(together.record().unwrap()),
                said(one_by_one.record().unwrap()),
                "round {round}"
            );
            assert_eq!(
                said(&store(&many).load(&key)),
                said(&store(&one).load(&key)),
                "round {round}, as saved"
            );
        }
    }

    #[test]
    fn files_marked_or_unmarked_together_change_nothing_when_they_cannot_be_saved() {
        let comparison = shown(3);
        let files: Vec<FileId> = comparison
            .files()
            .iter()
            .map(|file| file.id().clone())
            .collect();
        let dir = TempDir::new().unwrap();
        let mut coverage = reading(&dir, &comparison);
        coverage.mark_many(&files[..1], &CoverageSource::Reviewer);
        let before = coverage.record().unwrap().clone();
        std::fs::remove_dir_all(dir.path().join("coverage")).unwrap();
        std::fs::write(dir.path().join("coverage"), "in the way").unwrap();
        assert!(coverage.unmark_many(&files).is_empty());
        assert_eq!(coverage.record(), Some(&before));
        coverage.mark_many(&files, &CoverageSource::Reviewer);
        assert_eq!(coverage.record(), Some(&before));
        assert!(coverage.notice.is_some(), "the reviewer is told");
    }
}
