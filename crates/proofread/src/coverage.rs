use std::path::PathBuf;

use proofread_atomic_file::{DOCUMENT_MAX_BYTES, read_bounded};
use proofread_coverage::{
    ChangeIdentity, CoverageError, CoverageMode, CoverageSource, Difference, FileCoverage,
    ReviewCoverage, Reviewed,
};
use proofread_review::{ComparisonId, FileId, ReviewKey};
use proofread_review_store::CoverageStore as MarkStore;
use proofread_ui_reader::coverage::{CoverageNotice, CoverageView, FileMark, Progress};
use serde::Deserialize;

use crate::review_files;
use crate::scope::ReviewScope;
use crate::state::StateStore;

const PREFERENCES_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CoverageStore {
    marks: MarkStore,
    preferences: PathBuf,
}

impl CoverageStore {
    pub(crate) fn beside(state: &StateStore) -> Self {
        let parent = state.path().parent();
        let sibling = |name: &str| parent.map_or_else(|| PathBuf::from(name), |p| p.join(name));
        Self {
            marks: MarkStore::new(review_files::beside(state, MarkStore::DIRECTORY)),
            preferences: sibling("preferences.json"),
        }
    }

    pub(crate) fn load(&self, key: &ReviewKey) -> ReviewCoverage {
        self.marks.load(key)
    }

    pub(crate) fn save(&self, record: &ReviewCoverage) -> std::io::Result<()> {
        self.marks.save(record)
    }

    pub(crate) fn load_mode(&self) -> CoverageMode {
        read_bounded(&self.preferences, DOCUMENT_MAX_BYTES)
            .and_then(|text| serde_json::from_str::<Preferences>(&text).ok())
            .filter(|saved| saved.version == PREFERENCES_VERSION)
            .and_then(|saved| CoverageMode::from_token(&saved.coverage))
            .unwrap_or_default()
    }
}

/// The reviewer's preferences document, written by hand: unknown keys are
/// ignored so a later build's keys do not blank this one's.
#[derive(Debug, Deserialize)]
struct Preferences {
    version: u32,
    coverage: String,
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
}

impl Default for Coverage {
    fn default() -> Self {
        Self::with_store(None)
    }
}

impl Coverage {
    pub(crate) fn store(&self) -> Option<CoverageStore> {
        self.store.clone()
    }

    pub(crate) fn with_store(store: Option<CoverageStore>) -> Self {
        let mode = store
            .as_ref()
            .map(CoverageStore::load_mode)
            .unwrap_or_default();
        Self {
            store,
            mode,
            scope: None,
            record: None,
            comparison: None,
            changes: Vec::new(),
            notice: None,
        }
    }

    pub(crate) fn mode(&self) -> CoverageMode {
        self.mode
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
        self.changes = comparison
            .map(|comparison| {
                comparison
                    .files()
                    .iter()
                    .map(|file| (file.id().clone(), ChangeIdentity::of(file)))
                    .collect()
            })
            .unwrap_or_default();
        self.comparison = id;
        true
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
        if !self.mode.is_shown() {
            return None;
        }
        let record = self.record.as_ref()?;
        if self.changes.is_empty() {
            return None;
        }
        let (reviewed, by) = record.total(self.changes.iter().map(|(file, change)| (file, change)));
        Some(Progress {
            reviewed,
            files: self.changes.len(),
            by,
            needs_look: record
                .needing_another_look(self.changes.iter().map(|(file, change)| (file, change))),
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
                Err(_) => tally.full += 1,
            }
        }
        if tally.recorded > 0 {
            if self.keep(&next) {
                self.record = Some(next);
            } else {
                tally.not_saved = tally.recorded;
                tally.recorded = 0;
                tally.recorded_files.clear();
            }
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
        let Some(store) = &self.store else {
            return true;
        };
        match store.save(record) {
            Ok(()) => true,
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

    #[test]
    fn the_mode_is_manual_until_chosen_and_then_what_was_chosen() {
        let dir = TempDir::new().unwrap();
        assert_eq!(store(&dir).load_mode(), CoverageMode::Manual);
        let write = |text: &str| std::fs::write(dir.path().join("preferences.json"), text).unwrap();
        write(r#"{"version": 1, "coverage": "off"}"#);
        assert_eq!(store(&dir).load_mode(), CoverageMode::Off);
        write(r#"{"version": 1, "coverage": "automatic", "later": true}"#);
        assert_eq!(store(&dir).load_mode(), CoverageMode::Automatic);
        write(r#"{"version": 1, "coverage": "sometimes"}"#);
        assert_eq!(store(&dir).load_mode(), CoverageMode::Manual);
        std::fs::write(dir.path().join("preferences.json"), "{ garbage").unwrap();
        assert_eq!(store(&dir).load_mode(), CoverageMode::Manual);
    }
}
