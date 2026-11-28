//! A reviewer's private review draft and the findings written in it.
//!
//! A review is the shared subject; each reviewer has one private draft of it.
//! The draft belongs to this device and to this reviewer: writing, editing or
//! removing a finding is a local change to local state. It is never a
//! submission and says nothing about what has been read, so it does not touch
//! coverage, verdicts or any forge.
//!
//! A finding is whatever the reviewer wanted to keep: a question, a note, an
//! observation, a defect. It is about a line, a file, or the whole comparison.
//! An anchored finding records what it was written against - the comparison's
//! pinned revisions, the file's identity and path, the side and line number,
//! and the original text with a little around it - so a later update can find
//! the place again or say honestly that it could not, while still showing the
//! original context. A row number or a line number alone is never the anchor.
//!
//! The draft is plain data with no Git, forge, or view types. Its durability
//! is the application core's concern; nothing here reads or writes a file.
//! A finding's own words are the only part an edit changes, so copies of it
//! shared elsewhere stay snapshots kept apart from the editable original.

use std::collections::{BTreeMap, BTreeSet};

use crate::carry::Carried;
use crate::comparison::{ChangedFile, Comparison, Content, FileSide};
use crate::id::{ComparisonId, DraftId, FileId, FindingId, ReviewId, ReviewSourceId, SnapshotId};

/// The most characters one finding may hold.
pub const MAX_FINDING_CHARS: usize = 8_000;

/// The most findings one draft may hold.
pub const MAX_FINDINGS: usize = 200;

/// How many lines of context are kept on each side of an anchored line.
pub(crate) const CONTEXT_LINES: usize = 2;

/// The most characters kept of an anchored line or one of its context lines.
pub(crate) const MAX_LINE_CHARS: usize = 240;

/// Why a draft refused a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DraftError {
    /// The finding has no words.
    Empty,
    /// The finding is longer than [`MAX_FINDING_CHARS`].
    TooLong,
    /// The draft already holds [`MAX_FINDINGS`] findings.
    Full,
    /// The draft has no such finding.
    Missing,
    /// The finding has no place in the review now, so it cannot be chosen for
    /// this destination until the reviewer places it again or removes it.
    Unplaced,
}

/// Where selected findings can go. Each destination has its own selection: a
/// finding chosen for one is not thereby chosen for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Destination {
    /// The review on the forge (a GitHub pull request).
    Forge,
    /// An agent handoff: a self-contained task a reviewer copies or saves.
    ///
    /// Choosing a finding for it publishes nothing, so a line finding that no
    /// longer has a place in the review can still be chosen: the handoff quotes
    /// what it was written on rather than anchoring a comment.
    Handoff,
}

impl Destination {
    /// A stable token naming the destination in saved data.
    pub fn token(self) -> &'static str {
        match self {
            Self::Forge => "forge",
            Self::Handoff => "handoff",
        }
    }

    /// The destination a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "forge" => Some(Self::Forge),
            "handoff" => Some(Self::Handoff),
            _ => None,
        }
    }
}

/// The most characters a destination's summary may hold.
pub const MAX_SUMMARY_CHARS: usize = 20_000;

/// Which side of a comparison a line number counts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The side the comparison is read from.
    Original,
    /// The side the comparison is read to.
    Modified,
}

impl Side {
    /// A stable token naming the side in saved data.
    pub fn token(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Modified => "modified",
        }
    }

    /// The side a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "original" => Some(Self::Original),
            "modified" => Some(Self::Modified),
            _ => None,
        }
    }
}

/// The comparison a finding was written against, exactly as it was pinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonContext {
    comparison: ComparisonId,
    original: SnapshotId,
    modified: SnapshotId,
    base_revision: String,
    head_revision: String,
}

impl ComparisonContext {
    /// Captures the comparison and the base and head revision ids the review
    /// was pinned to when the finding was written.
    pub fn new(
        comparison: &Comparison,
        base_revision: impl Into<String>,
        head_revision: impl Into<String>,
    ) -> Self {
        Self::restore(
            comparison.id().clone(),
            comparison.original().id().clone(),
            comparison.modified().id().clone(),
            base_revision,
            head_revision,
        )
    }

    /// Rebuilds a context from its saved parts.
    pub fn restore(
        comparison: ComparisonId,
        original: SnapshotId,
        modified: SnapshotId,
        base_revision: impl Into<String>,
        head_revision: impl Into<String>,
    ) -> Self {
        Self {
            comparison,
            original,
            modified,
            base_revision: base_revision.into(),
            head_revision: head_revision.into(),
        }
    }

    /// The comparison that was on screen.
    pub fn comparison(&self) -> &ComparisonId {
        &self.comparison
    }

    /// The snapshot that comparison read from.
    pub fn original(&self) -> &SnapshotId {
        &self.original
    }

    /// The snapshot that comparison read to.
    pub fn modified(&self) -> &SnapshotId {
        &self.modified
    }

    /// The full id of the target revision the review was pinned to.
    pub fn base_revision(&self) -> &str {
        &self.base_revision
    }

    /// The full id of the feature revision the review was pinned to.
    pub fn head_revision(&self) -> &str {
        &self.head_revision
    }
}

/// A changed file as a finding names it: by identity, with the paths it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileContext {
    file: FileId,
    path: String,
    old_path: Option<String>,
}

impl FileContext {
    /// Names a file by its identity and the paths it has now and had before.
    pub fn new(file: FileId, path: impl Into<String>, old_path: Option<String>) -> Self {
        Self {
            file,
            path: path.into(),
            old_path,
        }
    }

    pub(crate) fn of(file: &ChangedFile) -> Self {
        let old_path = match (file.original().version(), file.modified().version()) {
            (Some(original), Some(modified)) if original.path() != modified.path() => {
                Some(original.path().to_owned())
            }
            _ => None,
        };
        Self::new(file.id().clone(), file.path(), old_path)
    }

    /// The file's identity within its comparison.
    pub fn file(&self) -> &FileId {
        &self.file
    }

    /// The path the file has now (the original path of a deleted file).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The path a renamed file had before.
    pub fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }
}

/// A line of a file as it was when a finding was written: where, and what it
/// said, with the lines around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineContext {
    side: Side,
    line: usize,
    text: String,
    before: Vec<String>,
    after: Vec<String>,
}

impl LineContext {
    /// Rebuilds a line's context from its saved parts.
    pub fn new(
        side: Side,
        line: usize,
        text: impl Into<String>,
        before: Vec<String>,
        after: Vec<String>,
    ) -> Self {
        Self {
            side,
            line,
            text: text.into(),
            before,
            after,
        }
    }

    /// Which side's numbering [`Self::line`] counts in.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The one-based line number at the time of writing.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The line's own text at the time of writing.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The lines just before it, in file order.
    pub fn before(&self) -> &[String] {
        &self.before
    }

    /// The lines just after it, in file order.
    pub fn after(&self) -> &[String] {
        &self.after
    }
}

/// What a finding is about.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FindingTarget {
    /// The whole comparison.
    Comparison,
    /// One changed file, including one with no text diff.
    File(FileContext),
    /// One line of one changed file.
    Line(FileContext, LineContext),
}

impl FindingTarget {
    /// A target on the whole of `file`, when the comparison has it.
    pub fn file(comparison: &Comparison, file: &FileId) -> Option<Self> {
        comparison
            .file(file)
            .map(|changed| Self::File(FileContext::of(changed)))
    }

    /// A target on one line of `file`, when that line exists as text.
    ///
    /// The line's text and the lines around it are read from the comparison's
    /// own content, so what is recorded is what the reviewer was looking at.
    pub fn line(comparison: &Comparison, file: &FileId, side: Side, line: usize) -> Option<Self> {
        let changed = comparison.file(file)?;
        let content = match side {
            Side::Original => changed.original(),
            Side::Modified => changed.modified(),
        };
        let lines = text_lines(content)?;
        let index = line.checked_sub(1).filter(|index| *index < lines.len())?;
        let clip = |text: &str| text.chars().take(MAX_LINE_CHARS).collect::<String>();
        let before = lines[index.saturating_sub(CONTEXT_LINES)..index]
            .iter()
            .map(|text| clip(text))
            .collect();
        let after = lines[index + 1..(index + 1 + CONTEXT_LINES).min(lines.len())]
            .iter()
            .map(|text| clip(text))
            .collect();
        Some(Self::Line(
            FileContext::of(changed),
            LineContext::new(side, line, clip(lines[index]), before, after),
        ))
    }

    /// The file this target is about, when it is about one.
    pub fn file_context(&self) -> Option<&FileContext> {
        match self {
            Self::Comparison => None,
            Self::File(file) | Self::Line(file, _) => Some(file),
        }
    }
}

/// The lines of one side's text, when the side has text.
pub(crate) fn text_lines(side: &FileSide) -> Option<Vec<&str>> {
    match side.version()?.content() {
        Content::Text(text) => Some(text.lines().collect()),
        _ => None,
    }
}

/// One private finding: the reviewer's words and what they were written about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    id: FindingId,
    text: String,
    written_against: ComparisonContext,
    target: FindingTarget,
    /// Where the finding stands after a review update, when it has been
    /// carried to a later comparison. `written_against` and `target` are the
    /// original context and never change.
    pub(crate) carried: Option<Carried>,
}

impl Finding {
    /// Rebuilds a finding from its saved parts, with the same bounds a new
    /// one has.
    pub fn restore(
        id: FindingId,
        text: impl Into<String>,
        written_against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<Self, DraftError> {
        Ok(Self {
            id,
            text: checked_text(text.into())?,
            written_against,
            target,
            carried: None,
        })
    }

    /// The finding's stable identity inside its draft.
    pub fn id(&self) -> &FindingId {
        &self.id
    }

    /// The reviewer's words.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The comparison the finding was written against.
    pub fn written_against(&self) -> &ComparisonContext {
        &self.written_against
    }

    /// What the finding is about.
    pub fn target(&self) -> &FindingTarget {
        &self.target
    }
}

/// The words of a finding, trimmed and within bounds.
fn checked_text(text: String) -> Result<String, DraftError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(DraftError::Empty);
    }
    if text.chars().count() > MAX_FINDING_CHARS {
        return Err(DraftError::TooLong);
    }
    Ok(text.to_owned())
}

/// One reviewer's private collection of findings about one review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewDraft {
    id: DraftId,
    source: ReviewSourceId,
    review: ReviewId,
    pub(crate) findings: Vec<Finding>,
    next: u64,
    /// The findings chosen for each destination. A new finding is chosen for
    /// none.
    selections: BTreeMap<Destination, BTreeSet<FindingId>>,
    /// The summary the reviewer is writing for each destination.
    summaries: BTreeMap<Destination, String>,
}

impl ReviewDraft {
    /// An empty draft of the review `review` supplied by `source`.
    ///
    /// The draft's identity follows the review's, so drafts of separate
    /// reviews are distinct and one review always finds its own draft.
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self {
            id: DraftId::new(format!("{}\u{1f}{}", source.as_str(), review.as_str())),
            source,
            review,
            findings: Vec::new(),
            next: 1,
            selections: BTreeMap::new(),
            summaries: BTreeMap::new(),
        }
    }

    /// Rebuilds a draft from its saved parts, dropping nothing silently: the
    /// caller decides what to do with a finding that cannot be restored.
    pub fn restore(
        source: ReviewSourceId,
        review: ReviewId,
        next: u64,
        findings: Vec<Finding>,
    ) -> Self {
        let mut draft = Self::new(source, review);
        draft.findings = findings.into_iter().take(MAX_FINDINGS).collect();
        draft.next = next.max(1);
        draft
    }

    /// The draft's identity, derived from the review it is about.
    pub fn id(&self) -> &DraftId {
        &self.id
    }

    /// The source that supplied the review.
    pub fn source(&self) -> &ReviewSourceId {
        &self.source
    }

    /// The review this is the draft of.
    pub fn review(&self) -> &ReviewId {
        &self.review
    }

    /// The counter the next finding's identity is made from; saved so an
    /// identity is never handed out twice.
    pub fn next_sequence(&self) -> u64 {
        self.next
    }

    /// Every finding, in the order they were written.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// One finding by its identity.
    pub fn finding(&self, id: &FindingId) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.id() == id)
    }

    /// The findings about one file, whether about the file or a line of it.
    pub fn findings_in_file<'a>(&'a self, file: &'a FileId) -> impl Iterator<Item = &'a Finding> {
        self.findings.iter().filter(move |finding| {
            finding
                .target()
                .file_context()
                .is_some_and(|context| context.file() == file)
        })
    }

    /// Writes a new finding.
    pub fn add(
        &mut self,
        text: impl Into<String>,
        written_against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<FindingId, DraftError> {
        let text = checked_text(text.into())?;
        if self.findings.len() >= MAX_FINDINGS {
            return Err(DraftError::Full);
        }
        let id = FindingId::new(format!("finding-{}", self.next));
        self.next += 1;
        self.findings.push(Finding {
            id: id.clone(),
            text,
            written_against,
            target,
            carried: None,
        });
        Ok(id)
    }

    /// Replaces a finding's words. What it was written against is kept.
    pub fn edit(&mut self, id: &FindingId, text: impl Into<String>) -> Result<(), DraftError> {
        let text = checked_text(text.into())?;
        let finding = self
            .findings
            .iter_mut()
            .find(|finding| finding.id() == id)
            .ok_or(DraftError::Missing)?;
        finding.text = text;
        Ok(())
    }

    /// Removes a finding from the draft, returning it.
    pub fn remove(&mut self, id: &FindingId) -> Option<Finding> {
        let index = self
            .findings
            .iter()
            .position(|finding| finding.id() == id)?;
        for chosen in self.selections.values_mut() {
            chosen.remove(id);
        }
        Some(self.findings.remove(index))
    }

    /// Whether the finding is chosen for `destination`.
    pub fn is_selected(&self, destination: Destination, id: &FindingId) -> bool {
        self.selections
            .get(&destination)
            .is_some_and(|chosen| chosen.contains(id))
    }

    /// The findings chosen for `destination`, in the order they were written.
    pub fn selected(&self, destination: Destination) -> Vec<&Finding> {
        self.findings
            .iter()
            .filter(|finding| self.is_selected(destination, finding.id()))
            .collect()
    }

    /// Choose or release a finding for `destination`.
    ///
    /// Choosing a finding that has no place in the review (a line that was not
    /// found after an update) is refused: it cannot be sent as a comment on a
    /// line, and it is not turned into anything else. Releasing never fails.
    pub fn select(
        &mut self,
        destination: Destination,
        id: &FindingId,
        chosen: bool,
    ) -> Result<(), DraftError> {
        let finding = self.finding(id).ok_or(DraftError::Missing)?;
        if !chosen {
            if let Some(set) = self.selections.get_mut(&destination) {
                set.remove(id);
            }
            return Ok(());
        }
        if destination == Destination::Forge && finding.is_unmatched() {
            return Err(DraftError::Unplaced);
        }
        self.selections
            .entry(destination)
            .or_default()
            .insert(id.clone());
        Ok(())
    }

    /// Release these findings for `destination`, as after they were sent.
    pub fn release(&mut self, destination: Destination, ids: &[FindingId]) {
        if let Some(set) = self.selections.get_mut(&destination) {
            for id in ids {
                set.remove(id);
            }
        }
    }

    /// Release every finding of `destination` that has no place in the review.
    /// Returns how many were released.
    pub(crate) fn release_unplaced(&mut self, destination: Destination) -> usize {
        let unplaced: Vec<FindingId> = self
            .findings
            .iter()
            .filter(|finding| finding.is_unmatched() && self.is_selected(destination, finding.id()))
            .map(|finding| finding.id().clone())
            .collect();
        self.release(destination, &unplaced);
        unplaced.len()
    }

    /// The summary the reviewer is writing for `destination`, as typed.
    pub fn summary(&self, destination: Destination) -> &str {
        self.summaries.get(&destination).map_or("", String::as_str)
    }

    /// Keep the summary the reviewer is writing for `destination`. A summary of
    /// nothing but space is none.
    pub fn set_summary(
        &mut self,
        destination: Destination,
        text: impl Into<String>,
    ) -> Result<(), DraftError> {
        let text = text.into();
        if text.chars().count() > MAX_SUMMARY_CHARS {
            return Err(DraftError::TooLong);
        }
        if text.trim().is_empty() {
            self.summaries.remove(&destination);
        } else {
            self.summaries.insert(destination, text);
        }
        Ok(())
    }

    /// The saved selections and summaries, for writing the draft down.
    pub fn saved_selections(&self) -> impl Iterator<Item = (Destination, &BTreeSet<FindingId>)> {
        self.selections
            .iter()
            .filter(|(_, chosen)| !chosen.is_empty())
            .map(|(destination, chosen)| (*destination, chosen))
    }

    /// The destinations that have a summary kept, with it.
    pub fn saved_summaries(&self) -> impl Iterator<Item = (Destination, &str)> {
        self.summaries
            .iter()
            .map(|(destination, text)| (*destination, text.as_str()))
    }

    /// Bring back saved selections and summaries. Only findings the draft
    /// holds, and only choices the destination would accept now, are kept.
    pub fn restore_submission(
        &mut self,
        selections: impl IntoIterator<Item = (Destination, Vec<FindingId>)>,
        summaries: impl IntoIterator<Item = (Destination, String)>,
    ) {
        for (destination, ids) in selections {
            for id in ids {
                let _ = self.select(destination, &id, true);
            }
        }
        for (destination, text) in summaries {
            let _ = self.set_summary(destination, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ComparisonId;
    use crate::{
        ChangedFile, Comparison, Content, FileId, FileSide, ReviewId, ReviewSourceId, Snapshot,
        SnapshotId,
    };

    fn comparison() -> Comparison {
        let before = "one\ntwo\nthree\nfour\nfive\nsix\n";
        let after = "one\ntwo\nTHREE\nfour\nfive\nsix\nseven\n";
        Comparison::new(
            ComparisonId::new("git/branch/merge-base/aaa/bbb"),
            Snapshot::new(SnapshotId::new("aaa"), "main"),
            Snapshot::new(SnapshotId::new("bbb"), "topic"),
            [
                ChangedFile::new(
                    FileId::new("src/a.txt"),
                    FileSide::present("src/a.txt", Content::text(before)),
                    FileSide::present("src/a.txt", Content::text(after)),
                ),
                ChangedFile::new(
                    FileId::new("moved.txt"),
                    FileSide::present("old.txt", Content::text("same\n")),
                    FileSide::present("moved.txt", Content::text("same\n")),
                ),
                ChangedFile::new(
                    FileId::new("logo.bin"),
                    FileSide::present("logo.bin", Content::artifact("image/png", "png", vec![1u8])),
                    FileSide::present("logo.bin", Content::artifact("image/png", "png", vec![2u8])),
                ),
            ],
        )
    }

    fn context() -> ComparisonContext {
        ComparisonContext::new(&comparison(), "aaa111", "bbb222")
    }

    fn draft() -> ReviewDraft {
        ReviewDraft::new(
            ReviewSourceId::new("git/repo"),
            ReviewId::new("git/branch/main..topic"),
        )
    }

    #[test]
    fn a_line_finding_records_what_it_was_written_against() {
        let target =
            FindingTarget::line(&comparison(), &FileId::new("src/a.txt"), Side::Modified, 3)
                .expect("line 3 of the modified side exists");
        let mut draft = draft();
        let id = draft
            .add("Why uppercase here?", context(), target)
            .expect("a finding");

        let finding = draft.finding(&id).expect("the finding is kept");
        assert_eq!(finding.text(), "Why uppercase here?");
        assert_eq!(finding.written_against().base_revision(), "aaa111");
        assert_eq!(finding.written_against().head_revision(), "bbb222");
        assert_eq!(
            finding.written_against().comparison().as_str(),
            "git/branch/merge-base/aaa/bbb"
        );
        let FindingTarget::Line(file, line) = finding.target() else {
            panic!("a line target");
        };
        assert_eq!(file.file().as_str(), "src/a.txt");
        assert_eq!(file.path(), "src/a.txt");
        assert_eq!(file.old_path(), None);
        assert_eq!(line.side(), Side::Modified);
        assert_eq!(line.line(), 3);
        assert_eq!(line.text(), "THREE");
        assert_eq!(line.before(), ["one", "two"]);
        assert_eq!(line.after(), ["four", "five"]);
    }

    #[test]
    fn a_line_on_the_original_side_reads_the_original_text() {
        let target =
            FindingTarget::line(&comparison(), &FileId::new("src/a.txt"), Side::Original, 3)
                .expect("line 3 of the original side exists");
        let FindingTarget::Line(_, line) = target else {
            panic!("a line target");
        };
        assert_eq!(line.text(), "three");
    }

    #[test]
    fn context_stops_at_the_ends_of_the_file() {
        let target =
            FindingTarget::line(&comparison(), &FileId::new("src/a.txt"), Side::Modified, 7)
                .expect("the last line");
        let FindingTarget::Line(_, line) = target else {
            panic!("a line target");
        };
        assert_eq!(line.before(), ["five", "six"]);
        assert!(line.after().is_empty());
    }

    #[test]
    fn a_line_that_does_not_exist_cannot_be_anchored() {
        let c = comparison();
        let file = FileId::new("src/a.txt");
        assert!(FindingTarget::line(&c, &file, Side::Modified, 8).is_none());
        assert!(FindingTarget::line(&c, &file, Side::Modified, 0).is_none());
        assert!(FindingTarget::line(&c, &FileId::new("nope"), Side::Modified, 1).is_none());
        assert!(
            FindingTarget::line(&c, &FileId::new("logo.bin"), Side::Modified, 1).is_none(),
            "a file with no text has no line to anchor to"
        );
    }

    #[test]
    fn a_file_finding_keeps_the_identity_path_and_old_path_of_a_rename() {
        let target = FindingTarget::file(&comparison(), &FileId::new("moved.txt")).expect("file");
        let FindingTarget::File(file) = &target else {
            panic!("a file target");
        };
        assert_eq!(file.path(), "moved.txt");
        assert_eq!(file.old_path(), Some("old.txt"));
        assert!(FindingTarget::file(&comparison(), &FileId::new("logo.bin")).is_some());
    }

    #[test]
    fn findings_keep_distinct_identities_that_are_never_reused() {
        let mut draft = draft();
        let first = draft
            .add("a", context(), FindingTarget::Comparison)
            .unwrap();
        let second = draft
            .add("b", context(), FindingTarget::Comparison)
            .unwrap();
        assert_ne!(first, second);
        draft.remove(&second).expect("removed");
        let third = draft
            .add("c", context(), FindingTarget::Comparison)
            .unwrap();
        assert_ne!(
            third, second,
            "a removed finding's identity is not handed out again"
        );
    }

    #[test]
    fn editing_changes_the_words_and_nothing_it_was_written_against() {
        let mut draft = draft();
        let target = FindingTarget::file(&comparison(), &FileId::new("src/a.txt")).unwrap();
        let id = draft.add("first", context(), target.clone()).unwrap();
        draft.edit(&id, "second thoughts").unwrap();
        let finding = draft.finding(&id).unwrap();
        assert_eq!(finding.text(), "second thoughts");
        assert_eq!(finding.target(), &target);
        assert_eq!(finding.written_against(), &context());
    }

    #[test]
    fn removing_a_finding_removes_only_that_finding() {
        let mut draft = draft();
        let keep = draft
            .add("keep", context(), FindingTarget::Comparison)
            .unwrap();
        let drop = draft
            .add("drop", context(), FindingTarget::Comparison)
            .unwrap();
        assert_eq!(
            draft.remove(&drop).map(|f| f.text().to_owned()).as_deref(),
            Some("drop")
        );
        assert_eq!(draft.findings().len(), 1);
        assert!(draft.finding(&keep).is_some());
        assert!(draft.remove(&drop).is_none());
    }

    #[test]
    fn a_finding_needs_words_and_stays_within_bounds() {
        let mut draft = draft();
        assert_eq!(
            draft.add("  \n ", context(), FindingTarget::Comparison),
            Err(DraftError::Empty)
        );
        let long = "x".repeat(MAX_FINDING_CHARS + 1);
        assert_eq!(
            draft.add(long, context(), FindingTarget::Comparison),
            Err(DraftError::TooLong)
        );
        for _ in 0..MAX_FINDINGS {
            draft
                .add("f", context(), FindingTarget::Comparison)
                .unwrap();
        }
        assert_eq!(
            draft.add("one more", context(), FindingTarget::Comparison),
            Err(DraftError::Full)
        );
        let id = draft.findings()[0].id().clone();
        assert_eq!(draft.edit(&id, ""), Err(DraftError::Empty));
        assert_eq!(
            draft.edit(&FindingId::new("missing"), "x"),
            Err(DraftError::Missing)
        );
    }

    #[test]
    fn drafts_of_different_reviews_have_different_identities() {
        let a = ReviewDraft::new(
            ReviewSourceId::new("git/repo"),
            ReviewId::new("main..topic"),
        );
        let b = ReviewDraft::new(
            ReviewSourceId::new("git/repo"),
            ReviewId::new("main..other"),
        );
        let c = ReviewDraft::new(
            ReviewSourceId::new("git/other"),
            ReviewId::new("main..topic"),
        );
        assert_ne!(a.id(), b.id());
        assert_ne!(a.id(), c.id());
        assert_eq!(
            a.id(),
            ReviewDraft::new(a.source().clone(), a.review().clone()).id()
        );
    }

    #[test]
    fn findings_are_found_by_where_they_belong() {
        let c = comparison();
        let mut draft = draft();
        let line = FindingTarget::line(&c, &FileId::new("src/a.txt"), Side::Modified, 3).unwrap();
        let file = FindingTarget::file(&c, &FileId::new("src/a.txt")).unwrap();
        draft.add("line", context(), line).unwrap();
        draft.add("file", context(), file).unwrap();
        draft
            .add("all", context(), FindingTarget::Comparison)
            .unwrap();
        assert_eq!(draft.findings_in_file(&FileId::new("src/a.txt")).count(), 2);
        assert_eq!(draft.findings_in_file(&FileId::new("moved.txt")).count(), 0);
    }
}
