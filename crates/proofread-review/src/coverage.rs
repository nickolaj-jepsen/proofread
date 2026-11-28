//! File coverage: which changed files of a review have been marked
//! **Reviewed**, by whom or what, and for which change.
//!
//! Coverage is the reviewer's private record of progress. It is not approval:
//! a mark says a source covered one file's change, never that the change is
//! good, and it is neither a finding nor a verdict. Writing, replying to or
//! removing a finding, and submitting a verdict, are not coverage operations
//! and never reach this module.
//!
//! A mark covers one *change*, not a path or a row. It records the
//! [`ChangeIdentity`] it was made against - the path, content identity and
//! mode of each side - so a review that is later read where that file changed
//! differently does not show the old mark as covering the new change. A new
//! commit id alone does not alter a change's identity.
//!
//! Collection follows a [`CoverageMode`], a personal preference that applies
//! across reviews. The record itself refuses a mark made while the mode is
//! [`CoverageMode::Off`], so no caller - a keyboard command, a navigation rule
//! or a plugin - can collect coverage the reviewer turned off; turning
//! coverage off never erases a mark already made.
//!
//! Like the draft, this is plain data: nothing here reads a clock, a file or a
//! repository. Its durability is the application core's concern.

use crate::comparison::{ChangedFile, Content, FileSide};
use crate::id::{FileId, ReviewId, ReviewSourceId};

/// The most marks one review's record may hold.
pub const MAX_MARKS: usize = 5_000;

/// How coverage is collected, as the reviewer's personal preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CoverageMode {
    /// Only an explicit mark by the reviewer covers a file. The default.
    #[default]
    Manual,
    /// Proofread's navigation rule may also mark a file. The rule itself is not
    /// part of this model; a mode that selects it marks nothing until the rule
    /// exists.
    Automatic,
    /// Nothing is collected and nothing is shown. Marks already made are kept.
    Off,
}

impl CoverageMode {
    /// A stable token naming the mode in saved data.
    pub fn token(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
            Self::Off => "off",
        }
    }

    /// The mode a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "manual" => Some(Self::Manual),
            "automatic" => Some(Self::Automatic),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Whether any new mark may be collected in this mode.
    pub fn collects(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Whether coverage is shown to the reviewer in this mode.
    pub fn is_shown(self) -> bool {
        self.collects()
    }
}

/// Who or what made a mark.
///
/// The total counts every source together and keeps each attributable. A
/// source that does not exist yet is a variant added later, so the shape of a
/// mark does not change.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CoverageSource {
    /// The reviewer, by an explicit action.
    Reviewer,
    /// Proofread's automatic navigation rule: the reviewer moved on from a file
    /// after the end of its displayed diff had been on screen.
    Automatic,
}

impl CoverageSource {
    /// A stable token naming the source in saved data.
    pub fn token(&self) -> String {
        match self {
            Self::Reviewer => "reviewer".to_owned(),
            Self::Automatic => "automatic".to_owned(),
        }
    }

    /// The source a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "reviewer" => Some(Self::Reviewer),
            "automatic" => Some(Self::Automatic),
            _ => None,
        }
    }

    /// Who made the mark, in words for the reviewer.
    pub fn who(&self) -> String {
        match self {
            Self::Reviewer => "you, manually".to_owned(),
            Self::Automatic => "Proofread's automatic rule".to_owned(),
        }
    }

    /// How many files this source covered, in words for the total.
    pub fn tally(&self, files: usize) -> String {
        match self {
            Self::Reviewer => format!("{files} by you, manually"),
            Self::Automatic => format!("{files} automatically"),
        }
    }

    /// Where the source sorts in a total: the reviewer's own marks first.
    fn rank(&self) -> u8 {
        match self {
            Self::Reviewer => 0,
            Self::Automatic => 1,
        }
    }
}

/// One side of a file change as a mark identifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideIdentity {
    path: String,
    content: String,
    mode: Option<String>,
}

impl SideIdentity {
    /// Names a side by its path, content identity and mode.
    pub fn new(path: impl Into<String>, content: impl Into<String>, mode: Option<String>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
            mode,
        }
    }

    /// The path the side had.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The identity of the side's content.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// The mode the side is stored with, when its source declared one.
    pub fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }

    fn of(side: &FileSide) -> Option<Self> {
        let version = side.version()?;
        let content = match version.identity() {
            Some(identity) => format!("id:{identity}"),
            None => content_token(version.content()),
        };
        Some(Self::new(
            version.path(),
            content,
            version.mode().map(str::to_owned),
        ))
    }
}

/// An identity for content its source gave no identity for.
///
/// Loaded content is identified by a digest of its bytes. Content the source
/// described but did not load is identified by what it declared (type, schema
/// and size), which is all that is known of it.
fn content_token(content: &Content) -> String {
    match content {
        Content::Text(text) => format!("text:{}:{}", text.len(), digest(text.as_bytes())),
        Content::Artifact(artifact) => format!(
            "artifact:{}:{}:{}:{}",
            artifact.media_type(),
            artifact.schema(),
            artifact.len(),
            digest(artifact.bytes())
        ),
        Content::Unloaded(unloaded) => format!(
            "unloaded:{}:{}:{}",
            unloaded.media_type(),
            unloaded.schema(),
            unloaded
                .size()
                .map_or_else(|| "unknown".to_owned(), |size| size.to_string())
        ),
    }
}

/// Two FNV-1a digests of `bytes` with different seeds, as one hex string.
fn digest(bytes: &[u8]) -> String {
    let fold = |seed: u64| {
        bytes.iter().fold(seed, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    format!(
        "{:016x}{:016x}",
        fold(0xcbf2_9ce4_8422_2325),
        fold(0x8422_2325_cbf2_9ce4)
    )
}

/// The identity of one file change: what each side was, and where.
///
/// Two changes with equal identities are the same change to a reviewer, even in
/// different commits; any difference in a path, a content or a mode is a
/// different change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeIdentity {
    before: Option<SideIdentity>,
    after: Option<SideIdentity>,
}

impl ChangeIdentity {
    /// Names a change by its two sides; a missing side is `None`.
    pub fn new(before: Option<SideIdentity>, after: Option<SideIdentity>) -> Self {
        Self { before, after }
    }

    /// The identity of the change a comparison shows for `file`.
    pub fn of(file: &ChangedFile) -> Self {
        Self::new(
            SideIdentity::of(file.original()),
            SideIdentity::of(file.modified()),
        )
    }

    /// The original side, absent for an added file.
    pub fn before(&self) -> Option<&SideIdentity> {
        self.before.as_ref()
    }

    /// The modified side, absent for a deleted file.
    pub fn after(&self) -> Option<&SideIdentity> {
        self.after.as_ref()
    }
}

/// Why a record refused a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoverageError {
    /// Coverage is off: nothing is collected or changed.
    Off,
    /// The record already holds [`MAX_MARKS`] marks.
    Full,
}

/// A file-level coverage mark: one file change of one review was covered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewed {
    file: FileId,
    change: ChangeIdentity,
    source: CoverageSource,
    at: u64,
}

impl Reviewed {
    /// Rebuilds a mark from its saved parts.
    pub fn restore(file: FileId, change: ChangeIdentity, source: CoverageSource, at: u64) -> Self {
        Self {
            file,
            change,
            source,
            at,
        }
    }

    /// The file within its comparison.
    pub fn file(&self) -> &FileId {
        &self.file
    }

    /// The change the mark covers.
    pub fn change(&self) -> &ChangeIdentity {
        &self.change
    }

    /// Who or what made the mark.
    pub fn source(&self) -> &CoverageSource {
        &self.source
    }

    /// When it was made, in seconds since the Unix epoch.
    pub fn at(&self) -> u64 {
        self.at
    }
}

/// What a record says about one file's current change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCoverage<'a> {
    /// No mark covers this change.
    Unreviewed,
    /// A mark covers exactly this change.
    Reviewed(&'a Reviewed),
    /// The file has a mark, but for a different change. It does not cover this
    /// one; it stays stored.
    Earlier(&'a Reviewed),
}

/// How many files each source covered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCount {
    /// Who made these marks, in words.
    pub who: String,
    /// How many of the counted files they cover.
    pub files: usize,
    /// The count said with who made the marks ("2 automatically").
    pub tally: String,
}

/// One reviewer's private coverage of one review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewCoverage {
    source: ReviewSourceId,
    review: ReviewId,
    marks: Vec<Reviewed>,
}

impl ReviewCoverage {
    /// An empty record of the review `review` supplied by `source`.
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self {
            source,
            review,
            marks: Vec::new(),
        }
    }

    /// Rebuilds a record from its saved parts. A mark that repeats another's
    /// file and change is dropped, so a record never holds a duplicate.
    pub fn restore(source: ReviewSourceId, review: ReviewId, marks: Vec<Reviewed>) -> Self {
        let mut record = Self::new(source, review);
        for mark in marks {
            if record.marks.len() >= MAX_MARKS
                || record
                    .marks
                    .iter()
                    .any(|kept| kept.file == mark.file && kept.change == mark.change)
            {
                continue;
            }
            record.marks.push(mark);
        }
        record
    }

    /// The source that supplied the review.
    pub fn source(&self) -> &ReviewSourceId {
        &self.source
    }

    /// The review this is the record of.
    pub fn review(&self) -> &ReviewId {
        &self.review
    }

    /// Every stored mark, including any for a change that is no longer shown.
    pub fn marks(&self) -> &[Reviewed] {
        &self.marks
    }

    /// What the record says about `file` as it changes now.
    pub fn coverage_of(&self, file: &FileId, change: &ChangeIdentity) -> FileCoverage<'_> {
        let mut earlier = None;
        for mark in self.marks.iter().filter(|mark| &mark.file == file) {
            if &mark.change == change {
                return FileCoverage::Reviewed(mark);
            }
            earlier = Some(mark);
        }
        earlier.map_or(FileCoverage::Unreviewed, FileCoverage::Earlier)
    }

    /// Marks `file`'s `change` reviewed by `source` at `at`.
    ///
    /// Returns whether a mark was added: a change that is already covered keeps
    /// the mark it has, with its original source and time, and adds nothing.
    /// Refused while `mode` collects nothing.
    pub fn mark(
        &mut self,
        mode: CoverageMode,
        file: FileId,
        change: ChangeIdentity,
        source: CoverageSource,
        at: u64,
    ) -> Result<bool, CoverageError> {
        if !mode.collects() {
            return Err(CoverageError::Off);
        }
        if matches!(self.coverage_of(&file, &change), FileCoverage::Reviewed(_)) {
            return Ok(false);
        }
        if self.marks.len() >= MAX_MARKS {
            return Err(CoverageError::Full);
        }
        self.marks.push(Reviewed {
            file,
            change,
            source,
            at,
        });
        Ok(true)
    }

    /// Removes the mark that covers `file`'s `change`, returning it. A mark for
    /// another change of the file is left alone. Refused while `mode` collects
    /// nothing, so Off changes nothing at all.
    pub fn unmark(
        &mut self,
        mode: CoverageMode,
        file: &FileId,
        change: &ChangeIdentity,
    ) -> Result<Option<Reviewed>, CoverageError> {
        if !mode.collects() {
            return Err(CoverageError::Off);
        }
        let position = self
            .marks
            .iter()
            .position(|mark| &mark.file == file && &mark.change == change);
        Ok(position.map(|index| self.marks.remove(index)))
    }

    /// How many of `files` are covered, and by whom, counting each file once.
    pub fn total<'a>(
        &self,
        files: impl IntoIterator<Item = (&'a FileId, &'a ChangeIdentity)>,
    ) -> (usize, Vec<SourceCount>) {
        let mut counts: Vec<(u8, CoverageSource, SourceCount)> = Vec::new();
        let mut covered = 0;
        for (file, change) in files {
            if let FileCoverage::Reviewed(mark) = self.coverage_of(file, change) {
                covered += 1;
                let who = mark.source.who();
                match counts.iter_mut().find(|(_, _, count)| count.who == who) {
                    Some((_, _, count)) => count.files += 1,
                    None => counts.push((
                        mark.source.rank(),
                        mark.source.clone(),
                        SourceCount {
                            who,
                            files: 1,
                            tally: String::new(),
                        },
                    )),
                }
            }
        }
        counts.sort_by_key(|(rank, _, _)| *rank);
        let counts = counts
            .into_iter()
            .map(|(_, source, mut count)| {
                count.tally = source.tally(count.files);
                count
            })
            .collect();
        (covered, counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::SideFacts;

    fn record() -> ReviewCoverage {
        ReviewCoverage::new(
            ReviewSourceId::new("git/repo"),
            ReviewId::new("main..topic"),
        )
    }

    fn file(id: &str, before: &str, after: &str) -> ChangedFile {
        ChangedFile::new(
            FileId::new(id),
            FileSide::present(id, Content::text(before)),
            FileSide::present(id, Content::text(after)),
        )
    }

    #[test]
    fn a_marked_change_is_reviewed_and_an_unmarked_one_is_not() {
        let a = file("a.txt", "1\n", "2\n");
        let b = file("b.txt", "1\n", "2\n");
        let mut coverage = record();
        let added = coverage
            .mark(
                CoverageMode::Manual,
                a.id().clone(),
                ChangeIdentity::of(&a),
                CoverageSource::Reviewer,
                1_000,
            )
            .unwrap();
        assert!(added);
        assert!(matches!(
            coverage.coverage_of(a.id(), &ChangeIdentity::of(&a)),
            FileCoverage::Reviewed(mark) if mark.at() == 1_000
        ));
        assert_eq!(
            coverage.coverage_of(b.id(), &ChangeIdentity::of(&b)),
            FileCoverage::Unreviewed
        );
    }

    #[test]
    fn marking_a_covered_change_again_keeps_the_first_mark_and_adds_none() {
        let a = file("a.txt", "1\n", "2\n");
        let mut coverage = record();
        for at in [10, 20] {
            coverage
                .mark(
                    CoverageMode::Manual,
                    a.id().clone(),
                    ChangeIdentity::of(&a),
                    CoverageSource::Reviewer,
                    at,
                )
                .unwrap();
        }
        assert_eq!(coverage.marks().len(), 1);
        assert_eq!(coverage.marks()[0].at(), 10);
    }

    #[test]
    fn off_refuses_every_mark_and_unmark_and_keeps_what_was_there() {
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                a.id().clone(),
                change.clone(),
                CoverageSource::Reviewer,
                5,
            )
            .unwrap();
        let b = file("b.txt", "1\n", "2\n");
        assert_eq!(
            coverage.mark(
                CoverageMode::Off,
                b.id().clone(),
                ChangeIdentity::of(&b),
                CoverageSource::Reviewer,
                6
            ),
            Err(CoverageError::Off)
        );
        assert_eq!(
            coverage.unmark(CoverageMode::Off, a.id(), &change),
            Err(CoverageError::Off)
        );
        assert_eq!(coverage.marks().len(), 1);
        assert!(matches!(
            coverage.coverage_of(a.id(), &change),
            FileCoverage::Reviewed(_)
        ));
    }

    #[test]
    fn a_mark_does_not_cover_a_file_whose_content_path_or_mode_differs() {
        let original = file("a.txt", "1\n", "2\n");
        let edited = file("a.txt", "1\n", "3\n");
        let renamed = ChangedFile::new(
            FileId::new("a.txt"),
            FileSide::present("old.txt", Content::text("1\n")),
            FileSide::present("a.txt", Content::text("2\n")),
        );
        let facts = |mode: &str| SideFacts::new().with_identity("blob").with_mode(mode);
        let side = |mode: &str| FileSide::present_with("a.txt", Content::text("x"), facts(mode));
        let plain = ChangedFile::new(FileId::new("a.txt"), side("100644"), side("100644"));
        let executable = ChangedFile::new(FileId::new("a.txt"), side("100644"), side("100755"));
        let mut coverage = record();
        for (marked, other) in [
            (&original, &edited),
            (&original, &renamed),
            (&plain, &executable),
        ] {
            let mut coverage = record();
            coverage
                .mark(
                    CoverageMode::Manual,
                    marked.id().clone(),
                    ChangeIdentity::of(marked),
                    CoverageSource::Reviewer,
                    1,
                )
                .unwrap();
            assert!(matches!(
                coverage.coverage_of(other.id(), &ChangeIdentity::of(other)),
                FileCoverage::Earlier(_)
            ));
        }
        // The mark of the earlier change is still stored, not discarded.
        coverage
            .mark(
                CoverageMode::Manual,
                original.id().clone(),
                ChangeIdentity::of(&original),
                CoverageSource::Reviewer,
                1,
            )
            .unwrap();
        coverage
            .mark(
                CoverageMode::Manual,
                edited.id().clone(),
                ChangeIdentity::of(&edited),
                CoverageSource::Reviewer,
                2,
            )
            .unwrap();
        assert_eq!(coverage.marks().len(), 2);
    }

    #[test]
    fn a_declared_identity_stands_for_the_content_whatever_the_loaded_bytes_say() {
        let side = |bytes: &str| {
            FileSide::present_with(
                "a.bin",
                Content::text(bytes),
                SideFacts::new().with_identity("abc123"),
            )
        };
        let one = ChangedFile::new(FileId::new("a.bin"), FileSide::Missing, side("x"));
        let two = ChangedFile::new(FileId::new("a.bin"), FileSide::Missing, side("y"));
        assert_eq!(ChangeIdentity::of(&one), ChangeIdentity::of(&two));
    }

    #[test]
    fn the_total_counts_each_covered_file_once_by_who_covered_it() {
        let a = file("a.txt", "1\n", "2\n");
        let b = file("b.txt", "1\n", "2\n");
        let c = file("c.txt", "1\n", "2\n");
        let mut coverage = record();
        for changed in [&a, &c] {
            coverage
                .mark(
                    CoverageMode::Manual,
                    changed.id().clone(),
                    ChangeIdentity::of(changed),
                    CoverageSource::Reviewer,
                    1,
                )
                .unwrap();
        }
        let identities =
            [&a, &b, &c].map(|changed| (changed.id().clone(), ChangeIdentity::of(changed)));
        let (covered, by) = coverage.total(identities.iter().map(|(id, change)| (id, change)));
        assert_eq!(covered, 2);
        assert_eq!(
            by,
            vec![SourceCount {
                who: "you, manually".to_owned(),
                files: 2,
                tally: "2 by you, manually".to_owned()
            }]
        );
    }

    #[test]
    fn the_total_keeps_manual_and_automatic_marks_apart_reviewer_first() {
        let files: Vec<ChangedFile> = ["a", "b", "c", "d"]
            .map(|name| file(&format!("{name}.txt"), "1\n", "2\n"))
            .into();
        let mut coverage = record();
        for (changed, source) in files.iter().zip([
            CoverageSource::Automatic,
            CoverageSource::Automatic,
            CoverageSource::Reviewer,
        ]) {
            coverage
                .mark(
                    CoverageMode::Automatic,
                    changed.id().clone(),
                    ChangeIdentity::of(changed),
                    source,
                    1,
                )
                .unwrap();
        }
        let identities: Vec<_> = files
            .iter()
            .map(|changed| (changed.id().clone(), ChangeIdentity::of(changed)))
            .collect();
        let (covered, by) = coverage.total(identities.iter().map(|(id, change)| (id, change)));
        assert_eq!(covered, 3);
        let tallies: Vec<&str> = by.iter().map(|count| count.tally.as_str()).collect();
        assert_eq!(tallies, ["1 by you, manually", "2 automatically"]);
    }

    #[test]
    fn source_tokens_round_trip_and_a_token_from_a_newer_build_is_unknown() {
        for source in [CoverageSource::Reviewer, CoverageSource::Automatic] {
            assert_eq!(CoverageSource::from_token(&source.token()), Some(source));
        }
        assert_eq!(CoverageSource::from_token("plugin:whatever"), None);
    }

    #[test]
    fn unmarking_removes_only_the_mark_of_that_change() {
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                a.id().clone(),
                change.clone(),
                CoverageSource::Reviewer,
                1,
            )
            .unwrap();
        let removed = coverage
            .unmark(CoverageMode::Manual, a.id(), &change)
            .unwrap();
        assert_eq!(removed.map(|mark| mark.at()), Some(1));
        assert_eq!(
            coverage.coverage_of(a.id(), &change),
            FileCoverage::Unreviewed
        );
        assert_eq!(
            coverage.unmark(CoverageMode::Manual, a.id(), &change),
            Ok(None)
        );
    }

    #[test]
    fn mode_tokens_round_trip_and_manual_is_the_default() {
        for mode in [
            CoverageMode::Manual,
            CoverageMode::Automatic,
            CoverageMode::Off,
        ] {
            assert_eq!(CoverageMode::from_token(mode.token()), Some(mode));
        }
        assert_eq!(CoverageMode::default(), CoverageMode::Manual);
        assert_eq!(CoverageMode::from_token("nonsense"), None);
    }
}
