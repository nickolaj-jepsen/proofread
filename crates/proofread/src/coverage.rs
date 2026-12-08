//! Coverage on this device: the reviewer's marks of each review, and the
//! personal preference that says whether they are collected.
//!
//! Marks are private, device-local state like a draft, and are kept the same
//! way: one file per review (`coverage/<digest>.json`) beside the workspace
//! state, written atomically and read back tolerantly. They live beside the
//! draft rather than inside it so that trouble with one cannot cost the other:
//! a draft file written before coverage existed is untouched and still loads,
//! and a coverage file that cannot be read never takes a finding with it.
//!
//! The mode is not a property of a review. It is one preference for the
//! reviewer, read from `preferences.json` beside the workspace state when a
//! window opens: `{"version": 1, "coverage": "manual" | "automatic" | "off"}`.
//! The reviewer writes that file by hand; nothing in the application changes
//! it. Manual is what applies when it is missing or unreadable.
//!
//! Nothing here makes a request or tells a forge anything: coverage is never
//! sent.

use std::io::Read as _;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use proofread_coverage::{
    ChangeIdentity, CoverageError, CoverageMode, CoverageSource, Difference, FileCoverage, Hold,
    ReviewCoverage, Reviewed, SideIdentity, SourceCount,
};
use proofread_review::{ComparisonId, FileId, ReviewKey};
use serde::{Deserialize, Serialize};

use crate::findings::ReviewScope;
use crate::review_files::{self, ReviewFiles};
use crate::state::StateStore;
use proofread_atomic_file::replace_atomically;

/// The only coverage document version this build writes and understands.
const COVERAGE_VERSION: u32 = 1;

/// The only preferences document version this build writes and understands.
const PREFERENCES_VERSION: u32 = 1;

/// The most bytes one coverage or preferences file may hold, read or written.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// The longest identity, path or token kept for one field.
const MAX_FIELD: usize = 4096;

/// Where this device keeps the reviewer's marks and coverage preference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CoverageStore {
    files: ReviewFiles,
    preferences: PathBuf,
}

impl CoverageStore {
    /// The coverage locations that belong to the application state at `state`:
    /// siblings of the workspace file, so one state directory holds them all.
    pub(crate) fn beside(state: &StateStore) -> Self {
        let parent = state.path().parent();
        let sibling = |name: &str| parent.map_or_else(|| PathBuf::from(name), |p| p.join(name));
        Self {
            files: review_files::beside(state, "coverage"),
            preferences: sibling("preferences.json"),
        }
    }

    fn file(&self, key: &ReviewKey) -> PathBuf {
        self.files.path(key, "json")
    }

    /// The marks saved for a review, or an empty record.
    pub(crate) fn load(&self, key: &ReviewKey) -> ReviewCoverage {
        self.read(key)
            .unwrap_or_else(|| ReviewCoverage::new(key.source().clone(), key.review().clone()))
    }

    fn read(&self, key: &ReviewKey) -> Option<ReviewCoverage> {
        let text = read_bounded(&self.file(key))?;
        let document: Document = serde_json::from_str(&text).ok()?;
        if document.version != COVERAGE_VERSION
            || document.source != key.source().as_str()
            || document.review != key.review().as_str()
        {
            return None;
        }
        let marks = document
            .marks
            .into_iter()
            .filter_map(|value| {
                serde_json::from_value::<MarkField>(value)
                    .ok()
                    .and_then(MarkField::into_mark)
            })
            .collect();
        let mut record = ReviewCoverage::restore(key.source().clone(), key.review().clone(), marks);
        record.restore_holds(
            document
                .holds
                .into_iter()
                .filter_map(|value| {
                    serde_json::from_value::<HoldField>(value)
                        .ok()
                        .and_then(HoldField::into_hold)
                })
                .collect(),
        );
        Some(record)
    }

    /// Replace the saved record of its review. An error means this change was
    /// not remembered; the previous file is intact.
    pub(crate) fn save(&self, record: &ReviewCoverage) -> std::io::Result<()> {
        let document = Document {
            version: COVERAGE_VERSION,
            source: record.source().as_str().to_owned(),
            review: record.review().as_str().to_owned(),
            marks: record
                .marks()
                .iter()
                .filter_map(|mark| serde_json::to_value(MarkField::of(mark)).ok())
                .collect(),
            holds: record
                .holds()
                .iter()
                .filter_map(|hold| serde_json::to_value(HoldField::of(hold)).ok())
                .collect(),
        };
        let text = serde_json::to_string_pretty(&document).map_err(std::io::Error::other)?;
        if text.len() > MAX_BYTES {
            return Err(std::io::Error::other(
                "the coverage exceeded its own read bound",
            ));
        }
        replace_atomically(&self.file(&record.key()), text.as_bytes())
    }

    /// The reviewer's coverage mode: what was saved, else Manual.
    pub(crate) fn load_mode(&self) -> CoverageMode {
        read_bounded(&self.preferences)
            .and_then(|text| serde_json::from_str::<Preferences>(&text).ok())
            .filter(|saved| saved.version == PREFERENCES_VERSION)
            .and_then(|saved| CoverageMode::from_token(&saved.coverage))
            .unwrap_or_default()
    }
}

fn read_bounded(path: &std::path::Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    let mut bounded = file.take(MAX_BYTES as u64 + 1);
    bounded.read_to_string(&mut text).ok()?;
    (text.len() <= MAX_BYTES).then_some(text)
}

/// The reviewer's preferences document, written by hand: unknown keys are
/// ignored so a later build's keys do not blank this one's.
#[derive(Debug, Deserialize)]
struct Preferences {
    version: u32,
    coverage: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    source: String,
    review: String,
    /// Parsed one by one, so one bad mark is dropped alone.
    marks: Vec<serde_json::Value>,
    /// Changes the reviewer unreviewed, which analyzers may not mark. Absent
    /// in a file written before holds existed, which is how every older file
    /// reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    holds: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HoldField {
    file: String,
    at: u64,
    before: Option<SideField>,
    after: Option<SideField>,
}

impl HoldField {
    fn of(hold: &Hold) -> Self {
        let side = |side: &SideIdentity| SideField {
            path: side.path().to_owned(),
            content: side.content().to_owned(),
            mode: side.mode().map(str::to_owned),
        };
        Self {
            file: hold.file().as_str().to_owned(),
            at: hold.at(),
            before: hold.change().before().map(side),
            after: hold.change().after().map(side),
        }
    }

    fn into_hold(self) -> Option<Hold> {
        // A hold has the shape of a mark's change, so it is read the same way.
        let mark = MarkField {
            file: self.file,
            by: CoverageSource::Reviewer.token(),
            at: self.at,
            before: self.before,
            after: self.after,
        }
        .into_mark()?;
        Some(Hold::restore(
            mark.file().clone(),
            mark.change().clone(),
            mark.at(),
        ))
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MarkField {
    file: String,
    by: String,
    at: u64,
    before: Option<SideField>,
    after: Option<SideField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SideField {
    path: String,
    content: String,
    mode: Option<String>,
}

impl MarkField {
    fn of(mark: &Reviewed) -> Self {
        let side = |side: &SideIdentity| SideField {
            path: side.path().to_owned(),
            content: side.content().to_owned(),
            mode: side.mode().map(str::to_owned),
        };
        Self {
            file: mark.file().as_str().to_owned(),
            by: mark.source().token(),
            at: mark.at(),
            before: mark.change().before().map(side),
            after: mark.change().after().map(side),
        }
    }

    fn into_mark(self) -> Option<Reviewed> {
        let bounded = |value: &str| value.len() <= MAX_FIELD;
        let side = |field: Option<SideField>| -> Option<Option<SideIdentity>> {
            match field {
                None => Some(None),
                Some(field)
                    if bounded(&field.path)
                        && bounded(&field.content)
                        && field.mode.as_deref().is_none_or(bounded) =>
                {
                    Some(Some(SideIdentity::new(
                        field.path,
                        field.content,
                        field.mode,
                    )))
                }
                Some(_) => None,
            }
        };
        if self.file.is_empty() || !bounded(&self.file) {
            return None;
        }
        let source = CoverageSource::from_token(&self.by)?;
        let before = side(self.before)?;
        let after = side(self.after)?;
        if before.is_none() && after.is_none() {
            return None;
        }
        Some(Reviewed::restore(
            FileId::new(self.file),
            ChangeIdentity::new(before, after),
            source,
            self.at,
        ))
    }
}

/// Seconds since the Unix epoch, now.
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// A time as the reviewer reads it: UTC, to the minute.
pub(crate) fn describe_time(seconds: u64) -> String {
    let (year, month, day) = civil_date(seconds);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3_600,
        rest % 3_600 / 60
    )
}

/// A day as the reviewer reads it where the hour does not matter: "26 Nov 2026"
/// (UTC).
pub(crate) fn describe_date(seconds: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (year, month, day) = civil_date(seconds);
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

/// The year, month and day of a time, in UTC.
fn civil_date(seconds: u64) -> (i64, i64, i64) {
    let days = (seconds / 86_400) as i64;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// What the workspace knows of one file's coverage, for the row and the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileMark {
    /// No mark covers this change.
    Unreviewed,
    /// A mark covers this change: who made it, and when, and whether
    /// Proofread's automatic rule made it rather than the reviewer.
    Reviewed {
        who: String,
        when: String,
        automatic: bool,
        /// The plugin's name when a named plugin's run made the mark.
        plugin: Option<String>,
    },
    /// A mark exists for an earlier change of this file; it covers nothing here,
    /// and the file needs another look. `why` is what differs.
    Earlier {
        who: String,
        when: String,
        why: Difference,
    },
}

impl FileMark {
    /// What the mark says of who made it and when, in words that do not rest on
    /// a symbol or a colour.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Unreviewed => "Not reviewed".to_owned(),
            Self::Reviewed {
                automatic: true,
                when,
                ..
            } => format!("Reviewed automatically, after its end was shown · {when}"),
            Self::Reviewed {
                plugin: Some(_),
                who,
                when,
                ..
            } => format!("Reviewed by plugin {who} · {when}"),
            Self::Reviewed { who, when, .. } => format!("Reviewed by {who} · {when}"),
            Self::Earlier { who, when, why } => format!(
                "Needs another look: {}. Earlier mark by {who} · {when}",
                why.phrase()
            ),
        }
    }

    /// Whether the mark covers the change.
    pub(crate) fn is_reviewed(&self) -> bool {
        matches!(self, Self::Reviewed { .. })
    }
}

/// The progress the reviewer is shown for the files of the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub(crate) reviewed: usize,
    pub(crate) files: usize,
    pub(crate) by: Vec<SourceCount>,
    /// How many files were covered once and now show a different change.
    pub(crate) needs_look: usize,
}

impl Progress {
    /// The total as the list column's footer says it: `5 of 9 reviewed · 4 by
    /// you · 1 by Test gaps`, then how many need another look.
    pub(crate) fn footer(&self) -> String {
        let mut text = format!("{} of {} reviewed", self.reviewed, self.files);
        for count in &self.by {
            text.push_str(" · ");
            text.push_str(&brief(count));
        }
        match self.needs_look {
            0 => {}
            1 => text.push_str(" · 1 needs another look"),
            count => text.push_str(&format!(" · {count} need another look")),
        }
        text
    }

    /// The total, said with who made the marks.
    pub(crate) fn phrase(&self) -> String {
        let noun = if self.files == 1 { "file" } else { "files" };
        let mut text = format!("{} of {} {noun} reviewed", self.reviewed, self.files);
        if !self.by.is_empty() {
            let parts: Vec<String> = self.by.iter().map(tally).collect();
            text.push_str(&format!(" ({})", parts.join(" · ")));
        }
        match self.needs_look {
            0 => {}
            1 => text.push_str(" · 1 needs another look"),
            count => text.push_str(&format!(" · {count} need another look")),
        }
        text
    }
}

/// One source's count as the footer says it, naming who marked the files but
/// not how: `4 by you`, `1 by Test gaps`.
fn brief(count: &SourceCount) -> String {
    match &count.source {
        CoverageSource::Reviewer => format!("{} by you", count.files),
        CoverageSource::Automatic => format!("{} automatically", count.files),
        CoverageSource::Plugin { title, .. } => format!("{} by {title}", count.files),
        _ => format!("{} files", count.files),
    }
}

/// The same count said to the reader at length: `4 by you, manually`.
///
/// The last arm is the required wildcard of a non-exhaustive source: a source
/// a later build adds is shown as its bare count rather than guessed at.
fn tally(count: &SourceCount) -> String {
    match &count.source {
        CoverageSource::Reviewer => format!("{} by you, manually", count.files),
        CoverageSource::Automatic => format!("{} automatically", count.files),
        CoverageSource::Plugin { title, .. } => format!("{} by {title}", count.files),
        _ => format!("{} files", count.files),
    }
}

/// Everything the detail region draws about coverage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CoverageView {
    pub(crate) mode: CoverageMode,
    /// Each file's state, by identity. Empty while coverage is off.
    pub(crate) marks: std::collections::HashMap<FileId, FileMark>,
    /// The files that show as not reviewed because the reviewer unreviewed this
    /// very change, so analyzers will not mark them until allowed.
    pub(crate) held: std::collections::HashSet<FileId>,
    pub(crate) progress: Option<Progress>,
    pub(crate) notice: Option<String>,
    /// The review whose marks these are.
    pub(crate) review: Option<ReviewKey>,
}

/// What a plugin's marks became: each requested file is counted once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarkTally {
    /// Marks that were recorded.
    pub(crate) recorded: usize,
    /// Files the review already showed as covered, by any source.
    pub(crate) present: usize,
    /// Marks not recorded because coverage is Off.
    pub(crate) off: usize,
    /// Marks not recorded because the review holds as many as it can.
    pub(crate) full: usize,
    /// Files the comparison on screen does not have.
    pub(crate) unknown: usize,
    /// Marks that could not be written to this device, so were not kept.
    pub(crate) not_saved: usize,
    /// Files the reviewer unreviewed, so analyzers may not mark them.
    pub(crate) held: usize,
    /// The files whose marks were recorded.
    pub(crate) recorded_files: Vec<FileId>,
    /// The files left unreviewed because the reviewer unreviewed them.
    pub(crate) held_files: Vec<FileId>,
}

/// The marks of the review on screen, the mode, and what the reviewer last
/// learned about keeping them.
pub(crate) struct Coverage {
    store: Option<CoverageStore>,
    mode: CoverageMode,
    scope: Option<ReviewScope>,
    record: Option<ReviewCoverage>,
    comparison: Option<ComparisonId>,
    changes: Vec<(FileId, ChangeIdentity)>,
    /// What the reviewer was last told, and the file it is about: said about a
    /// file it stops being shown once another file is selected, while a
    /// problem with keeping (no file) stays until the next change.
    notice: Option<(Option<FileId>, String)>,
}

impl Default for Coverage {
    fn default() -> Self {
        Self::with_store(None)
    }
}

impl Coverage {
    /// Where this device keeps the marks, when it keeps any.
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

    /// What to tell the reviewer now, given the file they are on.
    pub(crate) fn notice_for(&self, selected: Option<&FileId>) -> Option<&str> {
        let (about, text) = self.notice.as_ref()?;
        about
            .as_ref()
            .is_none_or(|file| Some(file) == selected)
            .then_some(text.as_str())
    }

    /// Say something about `file`, until another file is selected.
    pub(crate) fn say_about(&mut self, file: FileId, notice: impl Into<String>) {
        self.notice = Some((Some(file), notice.into()));
    }

    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    /// The comparison whose changes are known.
    pub(crate) fn comparison(&self) -> Option<&ComparisonId> {
        self.comparison.as_ref()
    }

    /// Open the record of the review `scope` names, or close it. Returns
    /// whether the open record changed.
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

    /// Learn the identity of each file change of the comparison on screen.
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

    /// Whether a review with files is on screen, so coverage has something to
    /// show: the mode control is offered, whatever the mode.
    pub(crate) fn has_review(&self) -> bool {
        self.record.is_some() && !self.changes.is_empty()
    }

    /// Whether marks are on screen and can be made.
    pub(crate) fn is_active(&self) -> bool {
        self.mode.is_shown() && self.has_review()
    }

    /// What the detail region should draw, with `selected` being read.
    pub(crate) fn view(&self, selected: Option<&FileId>) -> Option<CoverageView> {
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
            notice: self.notice_for(selected).map(str::to_owned),
            review: self.scope.as_ref().map(|scope| scope.key.clone()),
        })
    }

    fn change_of(&self, file: &FileId) -> Option<&ChangeIdentity> {
        self.changes
            .iter()
            .find(|(held, _)| held == file)
            .map(|(_, change)| change)
    }

    /// What is known of one file's coverage; `None` when coverage is not shown.
    pub(crate) fn mark_of(&self, file: &FileId) -> Option<FileMark> {
        if !self.mode.is_shown() {
            return None;
        }
        let record = self.record.as_ref()?;
        let change = self.change_of(file)?;
        let describe = |mark: &Reviewed| (mark.source().who(), describe_time(mark.at()));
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

    /// The total over the files of the comparison, when coverage is shown.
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

    /// How many covered files of the review on screen changed since they were
    /// marked; `None` while coverage is not shown.
    pub(crate) fn needing_another_look(&self) -> Option<usize> {
        self.progress().map(|progress| progress.needs_look)
    }

    /// How many files covered in the comparison on screen are not in `next`,
    /// neither under the same identity or path nor renamed from a covered path.
    ///
    /// Asked of the review as it was, before an update replaces it. A fact
    /// about the marks, so it counts whatever the mode.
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

    /// Mark one file reviewed by the reviewer. Returns whether a mark was made;
    /// a save that fails undoes the mark and says so, so nothing is shown as
    /// kept that was not.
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

    /// Mark many files of the comparison on screen at once for `source`, the
    /// way a plugin's run does: each by the change the comparison shows now,
    /// under the same rule as any one mark, and written to this device once.
    ///
    /// While coverage is Off nothing is recorded and nothing is written, so the
    /// store is left exactly as it was.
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
            match next.mark(self.mode, file.clone(), change, source.clone(), now()) {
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
                // Not kept is not shown as marked: the notice says why.
                tally.not_saved = tally.recorded;
                tally.recorded = 0;
                tally.recorded_files.clear();
            }
        }
        tally
    }

    /// Mark `change` of `file` reviewed in the review `review`, which need not
    /// be the one on screen: a file is marked for the review it was left in
    /// even when leaving it opened another. Returns whether the review on
    /// screen gained a mark.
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
                record.mark(self.mode, file.clone(), change, source, now()),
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
        let added = next.mark(self.mode, file.clone(), change, source, now())?;
        if added && !self.keep(&next) {
            return Ok(false);
        }
        self.record = Some(next);
        Ok(added)
    }

    /// Remove the mark that covers one file's current change.
    pub(crate) fn unmark(&mut self, file: &FileId) -> Result<bool, CoverageError> {
        let Some(change) = self.change_of(file).cloned() else {
            return Ok(false);
        };
        let Some(record) = self.record.as_ref() else {
            return Ok(false);
        };
        let mut next = record.clone();
        let removed = next
            .unmark_by_reviewer(self.mode, file, &change, now())?
            .is_some();
        if removed && !self.keep(&next) {
            return Ok(false);
        }
        self.record = Some(next);
        Ok(removed)
    }

    /// Let analyzers mark `file`'s current change again. Returns whether a hold
    /// ended; a save that fails keeps the hold and says so.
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

    /// The record of the open review, for reading what a run left in it.
    pub(crate) fn record(&self) -> Option<&ReviewCoverage> {
        self.record.as_ref()
    }

    /// The identity of the change each file of the comparison on screen shows.
    pub(crate) fn change_on_screen(&self, file: &FileId) -> Option<&ChangeIdentity> {
        self.change_of(file)
    }

    /// Remove marks a run made, by attribution, in one write. `files` are the
    /// files whose mark of `plugin`'s run `run` is to go. Works whatever the
    /// mode and holds nothing off. Returns the files removed, or `None` when the
    /// change could not be kept (the record is left as it was).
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

    /// Save `record`; on failure say so and report that it was not kept.
    fn keep(&mut self, record: &ReviewCoverage) -> bool {
        self.notice = None;
        let Some(store) = &self.store else {
            return true;
        };
        match store.save(record) {
            Ok(()) => true,
            Err(_) => {
                self.notice = Some((
                    None,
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
    use proofread_review::{ChangedFile, Content, FileSide, ReviewId, ReviewSourceId};
    use tempfile::TempDir;

    fn store(dir: &TempDir) -> CoverageStore {
        CoverageStore::beside(&StateStore::at(dir.path().join("workspace.json")))
    }

    fn record(review: &str) -> ReviewCoverage {
        let file = ChangedFile::new(
            FileId::new("a.txt"),
            FileSide::present("old.txt", Content::text("a\n")),
            FileSide::present("a.txt", Content::text("b\n")),
        );
        let gone = ChangedFile::new(
            FileId::new("gone.txt"),
            FileSide::present("gone.txt", Content::text("x\n")),
            FileSide::Missing,
        );
        let mut record =
            ReviewCoverage::new(ReviewSourceId::new("git/repo"), ReviewId::new(review));
        for (changed, source, at) in [
            (file, CoverageSource::Reviewer, 1_700_000_000),
            (gone, CoverageSource::Automatic, 1_700_000_100),
        ] {
            record
                .mark(
                    CoverageMode::Manual,
                    changed.id().clone(),
                    ChangeIdentity::of(&changed),
                    source,
                    at,
                )
                .unwrap();
        }
        record
    }

    #[test]
    fn saved_marks_read_back_exactly() {
        let dir = TempDir::new().unwrap();
        let saved = record("main..topic");
        store(&dir).save(&saved).unwrap();
        assert_eq!(store(&dir).load(&saved.key()), saved);
    }

    #[test]
    fn a_hold_is_kept_beside_the_marks_and_a_file_without_holds_loads() {
        let dir = TempDir::new().unwrap();
        let mut saved = record("main..topic");
        let reviewed = saved.marks()[0].clone();
        saved
            .unmark_by_reviewer(
                CoverageMode::Manual,
                reviewed.file(),
                reviewed.change(),
                1_700_000_500,
            )
            .unwrap();
        assert_eq!(saved.holds().len(), 1);
        store(&dir).save(&saved).unwrap();
        let loaded = store(&dir).load(&saved.key());
        assert_eq!(loaded, saved);
        assert!(loaded.is_held(reviewed.file(), reviewed.change()));
        // Nothing held: the key is not written, so an older reader's file is
        // byte-compatible, and a file without it loads with no holds.
        let mut none = loaded.clone();
        none.allow(reviewed.file(), reviewed.change());
        store(&dir).save(&none).unwrap();
        let text = std::fs::read_dir(dir.path().join("coverage"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<String>();
        assert!(!text.contains("\"holds\""), "{text}");
        assert!(store(&dir).load(&none.key()).holds().is_empty());
    }

    #[test]
    fn marks_of_separate_reviews_are_kept_apart() {
        let dir = TempDir::new().unwrap();
        let first = record("main..one");
        let second =
            ReviewCoverage::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        store(&dir).save(&first).unwrap();
        store(&dir).save(&second).unwrap();
        assert_eq!(store(&dir).load(&first.key()), first);
        assert!(store(&dir).load(&second.key()).marks().is_empty());
    }

    #[test]
    fn a_corrupt_or_foreign_file_is_no_marks_and_one_bad_mark_costs_only_itself() {
        let dir = TempDir::new().unwrap();
        let saved = record("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("coverage"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let good = std::fs::read_to_string(&file).unwrap();
        for garbage in ["{ nope", "", "{\"version\":99}"] {
            std::fs::write(&file, garbage).unwrap();
            assert!(store.load(&saved.key()).marks().is_empty());
        }
        std::fs::write(&file, good.replace("main..topic", "main..other")).unwrap();
        assert!(store.load(&saved.key()).marks().is_empty());
        std::fs::write(
            &file,
            good.replace("\"reviewer\"", "\"somebody-new\"")
                .replace("\"automatic\"", "\"somebody-new\""),
        )
        .unwrap();
        assert!(store.load(&saved.key()).marks().is_empty());
        let one_bad = good.replacen("\"reviewer\"", "\"somebody-new\"", 1);
        std::fs::write(&file, one_bad).unwrap();
        let kept = store.load(&saved.key());
        assert_eq!(kept.marks().len(), 1);
        assert_eq!(
            *kept.marks()[0].source(),
            CoverageSource::Automatic,
            "the mark of a source this build knows survives a neighbour it does not"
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

    #[test]
    fn the_total_says_how_many_files_need_another_look() {
        let progress = |needs_look| Progress {
            reviewed: 1,
            files: 3,
            by: Vec::new(),
            needs_look,
        };
        assert_eq!(progress(0).phrase(), "1 of 3 files reviewed");
        assert_eq!(
            progress(1).phrase(),
            "1 of 3 files reviewed · 1 needs another look"
        );
        assert_eq!(
            progress(2).phrase(),
            "1 of 3 files reviewed · 2 need another look"
        );
    }

    #[test]
    fn the_footer_names_who_marked_the_files_and_how_many_need_another_look() {
        let progress = Progress {
            reviewed: 6,
            files: 9,
            by: vec![
                SourceCount {
                    source: CoverageSource::Reviewer,
                    files: 4,
                },
                SourceCount {
                    source: CoverageSource::Automatic,
                    files: 1,
                },
                SourceCount {
                    source: CoverageSource::plugin("dev.example.tests", "Test gaps", 2),
                    files: 1,
                },
            ],
            needs_look: 2,
        };
        assert_eq!(
            progress.footer(),
            "6 of 9 reviewed · 4 by you · 1 automatically · 1 by Test gaps · 2 need another look"
        );
        assert_eq!(
            progress.phrase(),
            "6 of 9 files reviewed (4 by you, manually · 1 automatically · 1 by Test gaps) · 2 need another look"
        );
    }

    #[test]
    fn times_are_told_in_utc() {
        assert_eq!(describe_time(0), "1970-01-01 00:00 UTC");
        assert_eq!(describe_time(1_709_543_520), "2024-03-04 09:12 UTC");
    }
}

#[cfg(test)]
mod path_pin {
    use std::path::PathBuf;

    use proofread_review::{ReviewId, ReviewSourceId};

    use super::*;

    /// The file a review lives in is a promise to earlier builds: a changed
    /// digest or name would orphan what is already on disk.
    #[test]
    fn a_reviews_file_keeps_the_name_earlier_builds_gave_it() {
        let store = CoverageStore::beside(&StateStore::at("/state/workspace.json"));
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        assert_eq!(
            store.file(&key),
            PathBuf::from("/state/coverage/989beb5857cfc30ecc2f4bef0619dec3.json")
        );
    }
}
