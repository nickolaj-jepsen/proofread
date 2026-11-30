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
use crate::id::{FileId, ReviewId, ReviewKey, ReviewSourceId};

/// The most marks one review's record may hold.
pub const MAX_MARKS: usize = 5_000;

/// The most unreviewed-by-you holds one review's record keeps; the oldest are
/// dropped first.
pub const MAX_HOLDS: usize = 1_000;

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
    /// A named plugin's background run. The title is the plugin's name when it
    /// made the mark, kept so the mark stays attributed after the plugin is
    /// disabled or removed.
    Plugin {
        /// The plugin's stable identity.
        plugin: String,
        /// The plugin's name at the time.
        title: String,
        /// The run, within the review, that made the mark.
        run: u64,
    },
}

/// Separates the parts of a plugin source's token; it cannot occur in a
/// plugin identity and is unlikely in a title.
const TOKEN_SEPARATOR: char = '\u{1f}';

impl CoverageSource {
    /// A source for a plugin's run.
    pub fn plugin(plugin: impl Into<String>, title: impl Into<String>, run: u64) -> Self {
        Self::Plugin {
            plugin: plugin.into(),
            title: title.into(),
            run,
        }
    }

    /// A stable token naming the source in saved data.
    pub fn token(&self) -> String {
        match self {
            Self::Reviewer => "reviewer".to_owned(),
            Self::Automatic => "automatic".to_owned(),
            Self::Plugin { plugin, title, run } => {
                format!(
                    "plugin{TOKEN_SEPARATOR}{run}{TOKEN_SEPARATOR}{plugin}{TOKEN_SEPARATOR}{title}"
                )
            }
        }
    }

    /// The source a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "reviewer" => Some(Self::Reviewer),
            "automatic" => Some(Self::Automatic),
            _ => {
                let mut parts = token.splitn(4, TOKEN_SEPARATOR);
                if parts.next()? != "plugin" {
                    return None;
                }
                let run = parts.next()?.parse().ok()?;
                let plugin = parts.next()?;
                let title = parts.next()?;
                (!plugin.is_empty() && !title.is_empty()).then(|| Self::Plugin {
                    plugin: plugin.to_owned(),
                    title: title.to_owned(),
                    run,
                })
            }
        }
    }

    /// Who made the mark, in words for the reviewer.
    pub fn who(&self) -> String {
        match self {
            Self::Reviewer => "you, manually".to_owned(),
            Self::Automatic => "Proofread's automatic rule".to_owned(),
            Self::Plugin { title, run, .. } => format!("{title} (plugin, run {run})"),
        }
    }

    /// Whether this is a named plugin's mark.
    pub fn is_plugin(&self) -> bool {
        matches!(self, Self::Plugin { .. })
    }

    /// The run that made the mark, when a plugin did.
    pub fn run(&self) -> Option<u64> {
        match self {
            Self::Plugin { run, .. } => Some(*run),
            _ => None,
        }
    }

    /// How many files this source covered, in words for the total.
    pub fn tally(&self, files: usize) -> String {
        match self {
            Self::Reviewer => format!("{files} by you, manually"),
            Self::Automatic => format!("{files} automatically"),
            Self::Plugin { title, .. } => format!("{files} by {title}"),
        }
    }

    /// How many files this source covered, in the fewest words.
    pub fn brief(&self, files: usize) -> String {
        match self {
            Self::Reviewer => format!("{files} by you"),
            Self::Automatic => format!("{files} automatically"),
            Self::Plugin { title, .. } => format!("{files} by {title}"),
        }
    }

    /// What the total groups marks by: every run of one plugin is one source.
    fn group(&self) -> String {
        match self {
            Self::Plugin { plugin, .. } => format!("plugin:{plugin}"),
            other => other.token(),
        }
    }

    /// Where the source sorts in a total: the reviewer's own marks first,
    /// plugins last, each plugin after the one that sorts before its name.
    fn rank(&self) -> u8 {
        match self {
            Self::Reviewer => 0,
            Self::Automatic => 1,
            Self::Plugin { .. } => 2,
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

/// How a change differs from the one a mark covers, in the order a reviewer
/// most needs to hear it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Difference {
    /// A side's path differs: the file was renamed or moved.
    Path,
    /// The file's final content differs, or it is no longer present or absent
    /// as it was.
    Content,
    /// Only the baseline differs: the final file is the same as the one marked,
    /// but it is compared against something else, so what the diff shows has
    /// changed.
    Baseline,
    /// Only a file mode differs.
    Mode,
}

impl Difference {
    /// What differs, in words that continue "needs another look:".
    pub fn phrase(self) -> &'static str {
        match self {
            Self::Path => "the file was renamed or moved since it was marked",
            Self::Content => "its final content changed since it was marked",
            Self::Baseline => {
                "only its baseline changed since it was marked; the final file is identical, \
                 but the diff against it is not"
            }
            Self::Mode => "its file mode changed since it was marked",
        }
    }
}

impl ChangeIdentity {
    /// How `self`, the change a mark covers, differs from `now`, the change a
    /// comparison shows. `None` when they are the same change.
    pub fn difference_to(&self, now: &Self) -> Option<Difference> {
        if self == now {
            return None;
        }
        let side_path = |side: &Option<SideIdentity>| side.as_ref().map(|side| side.path.clone());
        let both_present =
            |a: &Option<SideIdentity>, b: &Option<SideIdentity>| a.is_some() && b.is_some();
        if (both_present(&self.before, &now.before)
            && side_path(&self.before) != side_path(&now.before))
            || (both_present(&self.after, &now.after)
                && side_path(&self.after) != side_path(&now.after))
        {
            return Some(Difference::Path);
        }
        let content = |side: &Option<SideIdentity>| side.as_ref().map(|side| side.content.clone());
        if content(&self.after) != content(&now.after) {
            return Some(Difference::Content);
        }
        if content(&self.before) != content(&now.before) {
            return Some(Difference::Baseline);
        }
        Some(Difference::Mode)
    }

    /// Whether a mark of `self` covers the change `now` shows: the same change,
    /// except that a mode nobody declared on one side or the other is not a
    /// difference. A source that cannot read modes (or a mark saved before modes
    /// were recorded) compares on paths and contents only; two declared modes
    /// that differ are still a different change.
    pub fn covers(&self, now: &Self) -> bool {
        let side = |mark: &Option<SideIdentity>, now: &Option<SideIdentity>| match (mark, now) {
            (Some(mark), Some(now)) => {
                mark.path == now.path
                    && mark.content == now.content
                    && match (&mark.mode, &now.mode) {
                        (Some(mark), Some(now)) => mark == now,
                        _ => true,
                    }
            }
            (None, None) => true,
            _ => false,
        };
        side(&self.before, &now.before) && side(&self.after, &now.after)
    }

    /// Whether the two changes name a path in common, on either side: the same
    /// file as far as a reviewer can tell, even when it was renamed since.
    pub fn shares_path_with(&self, other: &Self) -> bool {
        let paths = |change: &Self| -> Vec<String> {
            [&change.before, &change.after]
                .into_iter()
                .flatten()
                .map(|side| side.path.clone())
                .collect()
        };
        let theirs = paths(other);
        paths(self).iter().any(|path| theirs.contains(path))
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
    /// The reviewer unreviewed this change and has not allowed analyzers to
    /// mark it again, so a plugin's mark is refused.
    Held,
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
    /// The same count in the fewest words ("2 by you", "1 by Test gaps").
    pub brief: String,
}

/// A change the reviewer explicitly unreviewed, which analyzers may not mark
/// again until the reviewer says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    file: FileId,
    change: ChangeIdentity,
    at: u64,
}

impl Hold {
    /// Rebuilds a hold from its saved parts.
    pub fn restore(file: FileId, change: ChangeIdentity, at: u64) -> Self {
        Self { file, change, at }
    }

    /// The file within its comparison.
    pub fn file(&self) -> &FileId {
        &self.file
    }

    /// The change the reviewer unreviewed.
    pub fn change(&self) -> &ChangeIdentity {
        &self.change
    }

    /// When the reviewer unreviewed it, in seconds since the Unix epoch.
    pub fn at(&self) -> u64 {
        self.at
    }
}

/// One reviewer's private coverage of one review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewCoverage {
    source: ReviewSourceId,
    review: ReviewId,
    marks: Vec<Reviewed>,
    /// Changes the reviewer unreviewed, which a plugin may not mark. A hold is
    /// for one change of one file: a file whose change is a different one has
    /// no hold, and the same change read again has it still.
    holds: Vec<Hold>,
}

impl ReviewCoverage {
    /// An empty record of the review `review` supplied by `source`.
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self {
            source,
            review,
            marks: Vec::new(),
            holds: Vec::new(),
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

    /// The source and review together, as the key it is kept under.
    pub fn key(&self) -> ReviewKey {
        ReviewKey::new(self.source.clone(), self.review.clone())
    }

    /// Every stored mark, including any for a change that is no longer shown.
    pub fn marks(&self) -> &[Reviewed] {
        &self.marks
    }

    /// What the record says about `file` as it changes now.
    ///
    /// A file with no mark of its own may still be the same file as far as a
    /// reviewer can tell: a renamed file has another identity but a path in
    /// common with the change that was marked. Such a mark is an earlier one.
    pub fn coverage_of(&self, file: &FileId, change: &ChangeIdentity) -> FileCoverage<'_> {
        if let Some(mark) = self
            .marks
            .iter()
            .find(|mark| &mark.file == file && mark.change.covers(change))
        {
            return FileCoverage::Reviewed(mark);
        }
        self.earlier_marks(file, change)
            .into_iter()
            .map(|at| &self.marks[at])
            .max_by_key(|mark| mark.at)
            .map_or(FileCoverage::Unreviewed, FileCoverage::Earlier)
    }

    /// The positions of the marks that cover another change of this file.
    fn earlier_marks(&self, file: &FileId, change: &ChangeIdentity) -> Vec<usize> {
        let own: Vec<usize> = (0..self.marks.len())
            .filter(|at| &self.marks[*at].file == file)
            .collect();
        if !own.is_empty() {
            return own;
        }
        (0..self.marks.len())
            .filter(|at| self.marks[*at].change.shares_path_with(change))
            .collect()
    }

    /// How many of `files` have only an earlier mark: covered once, for a
    /// change they no longer show.
    pub fn needing_another_look<'a>(
        &self,
        files: impl IntoIterator<Item = (&'a FileId, &'a ChangeIdentity)>,
    ) -> usize {
        files
            .into_iter()
            .filter(|(file, change)| {
                matches!(self.coverage_of(file, change), FileCoverage::Earlier(_))
            })
            .count()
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
        if source == CoverageSource::Reviewer {
            // Marking the file is the reviewer taking it back: whatever they
            // unreviewed before no longer holds analyzers off it.
            self.holds.retain(|hold| hold.file != file);
        }
        if let FileCoverage::Reviewed(held) = self.coverage_of(&file, &change) {
            // The reviewer reading a file a plugin marked makes the mark theirs:
            // the total must not go on saying a plugin's run covered what the
            // reviewer has now read. Nothing else is ever replaced by a mark of
            // the same change.
            if source == CoverageSource::Reviewer && held.source.is_plugin() {
                let position = self
                    .marks
                    .iter()
                    .position(|mark| mark.file == file && mark.change == change);
                if let Some(position) = position {
                    self.marks[position] = Reviewed {
                        file,
                        change,
                        source,
                        at,
                    };
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if source.is_plugin() && self.is_held(&file, &change) {
            return Err(CoverageError::Held);
        }
        // A new mark replaces the one for the change this file had before: the
        // reviewer has now covered the file as it is.
        let earlier = self.earlier_marks(&file, &change);
        if !earlier.is_empty() {
            let mut at = 0;
            self.marks.retain(|_| {
                at += 1;
                !earlier.contains(&(at - 1))
            });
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

    /// Removes the mark that covers `file`'s `change`, returning it. When the
    /// file has only a mark for an earlier change, that one is removed instead,
    /// so the file reads as not reviewed. Refused while `mode` collects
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
        if let Some(index) = position {
            return Ok(Some(self.marks.remove(index)));
        }
        let earlier = self.earlier_marks(file, change);
        let mut removed = None;
        let mut at = 0;
        self.marks.retain(|mark| {
            at += 1;
            if earlier.contains(&(at - 1)) {
                removed.get_or_insert_with(|| mark.clone());
                false
            } else {
                true
            }
        });
        Ok(removed)
    }

    /// Removes the mark the reviewer is reversing and holds analyzers off that
    /// change until the reviewer marks the file or allows them again. Nothing is
    /// held when there was no mark to reverse.
    pub fn unmark_by_reviewer(
        &mut self,
        mode: CoverageMode,
        file: &FileId,
        change: &ChangeIdentity,
        at: u64,
    ) -> Result<Option<Reviewed>, CoverageError> {
        let removed = self.unmark(mode, file, change)?;
        if removed.is_some() {
            self.hold(file.clone(), change.clone(), at);
        }
        Ok(removed)
    }

    /// Holds analyzers off `file`'s `change`.
    pub fn hold(&mut self, file: FileId, change: ChangeIdentity, at: u64) {
        self.holds
            .retain(|hold| !(hold.file == file && hold.change == change));
        if self.holds.len() >= MAX_HOLDS {
            self.holds.remove(0);
        }
        self.holds.push(Hold { file, change, at });
    }

    /// Whether analyzers are held off `file`'s `change`.
    pub fn is_held(&self, file: &FileId, change: &ChangeIdentity) -> bool {
        self.holds
            .iter()
            .any(|hold| &hold.file == file && &hold.change == change)
    }

    /// The hold on `file`'s `change`, when there is one.
    pub fn hold_of(&self, file: &FileId, change: &ChangeIdentity) -> Option<&Hold> {
        self.holds
            .iter()
            .find(|hold| &hold.file == file && &hold.change == change)
    }

    /// Lets analyzers mark `file`'s `change` again. Returns whether a hold
    /// ended. Works whatever the mode: it collects nothing.
    pub fn allow(&mut self, file: &FileId, change: &ChangeIdentity) -> bool {
        let before = self.holds.len();
        self.holds
            .retain(|hold| !(&hold.file == file && &hold.change == change));
        self.holds.len() != before
    }

    /// Every hold, oldest first.
    pub fn holds(&self) -> &[Hold] {
        &self.holds
    }

    /// Brings back saved holds, bounded.
    pub fn restore_holds(&mut self, holds: Vec<Hold>) {
        for hold in holds {
            self.hold(hold.file, hold.change, hold.at);
        }
    }

    /// Removes the mark of `file` that a plugin's run `run` made, returning it.
    /// A mark of any other source, or of another run, is not touched. This is an
    /// undo of the run, not a collection of coverage, so it works whatever the
    /// mode, and it holds nothing off the file: it is not the reviewer's own
    /// unreview.
    pub fn remove_plugin_mark(
        &mut self,
        file: &FileId,
        plugin: &str,
        run: u64,
    ) -> Option<Reviewed> {
        let position = self.marks.iter().position(|mark| {
            &mark.file == file
                && matches!(&mark.source, CoverageSource::Plugin { plugin: held, run: made, .. }
                    if held == plugin && *made == run)
        })?;
        Some(self.marks.remove(position))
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
                let group = mark.source.group();
                match counts
                    .iter_mut()
                    .find(|(_, source, _)| source.group() == group)
                {
                    Some((_, _, count)) => count.files += 1,
                    None => counts.push((
                        mark.source.rank(),
                        mark.source.clone(),
                        SourceCount {
                            who: mark.source.who(),
                            files: 1,
                            tally: String::new(),
                            brief: String::new(),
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
                count.brief = source.brief(count.files);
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
        // Marking the changed file replaces the mark of the earlier change.
        assert_eq!(coverage.marks().len(), 1);
        assert_eq!(coverage.marks()[0].at(), 2);
    }

    #[test]
    fn a_mode_nobody_declared_on_one_side_is_never_a_mode_change() {
        let side = |mode: Option<&str>| {
            let facts = SideFacts::new().with_identity("blob");
            let facts = match mode {
                Some(mode) => facts.with_mode(mode),
                None => facts,
            };
            FileSide::present_with("a.txt", Content::text("x"), facts)
        };
        let file =
            |mode: Option<&str>| ChangedFile::new(FileId::new("a.txt"), side(mode), side(mode));
        // Marked while modes were known, read again while they are not, and
        // the other way round (a mark saved before modes were recorded).
        for (marked, now) in [
            (Some("100644"), None),
            (None, Some("100644")),
            (None, Some("100755")),
        ] {
            let (marked, now) = (file(marked), file(now));
            let mut coverage = record();
            coverage
                .mark(
                    CoverageMode::Manual,
                    marked.id().clone(),
                    ChangeIdentity::of(&marked),
                    CoverageSource::Reviewer,
                    1,
                )
                .unwrap();
            assert!(
                matches!(
                    coverage.coverage_of(now.id(), &ChangeIdentity::of(&now)),
                    FileCoverage::Reviewed(_)
                ),
                "a mode that is not known on one side carries the mark on paths and contents"
            );
        }
        // Two declared modes that differ still do not carry it.
        let (marked, now) = (file(Some("100644")), file(Some("100755")));
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                marked.id().clone(),
                ChangeIdentity::of(&marked),
                CoverageSource::Reviewer,
                1,
            )
            .unwrap();
        assert!(matches!(
            coverage.coverage_of(now.id(), &ChangeIdentity::of(&now)),
            FileCoverage::Earlier(_)
        ));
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
                tally: "2 by you, manually".to_owned(),
                brief: "2 by you".to_owned()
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
        let briefs: Vec<&str> = by.iter().map(|count| count.brief.as_str()).collect();
        assert_eq!(briefs, ["1 by you", "2 automatically"]);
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

    fn with_facts(before: (&str, &str, &str), after: (&str, &str, &str)) -> ChangedFile {
        let side = |(path, identity, mode): (&str, &str, &str)| {
            FileSide::present_with(
                path,
                Content::text("x"),
                SideFacts::new().with_identity(identity).with_mode(mode),
            )
        };
        ChangedFile::new(FileId::new(after.0), side(before), side(after))
    }

    #[test]
    fn a_difference_says_what_changed_and_a_baseline_alone_is_named_plainly() {
        let marked = ChangeIdentity::of(&with_facts(
            ("a.rs", "b1", "100644"),
            ("a.rs", "f1", "100644"),
        ));
        let of = |before, after| ChangeIdentity::of(&with_facts(before, after));
        assert_eq!(marked.difference_to(&marked.clone()), None);
        assert_eq!(
            marked.difference_to(&of(("a.rs", "b1", "100644"), ("a.rs", "f2", "100644"))),
            Some(Difference::Content)
        );
        assert_eq!(
            marked.difference_to(&of(("a.rs", "b2", "100644"), ("a.rs", "f1", "100644"))),
            Some(Difference::Baseline)
        );
        assert_eq!(
            marked.difference_to(&of(("a.rs", "b1", "100644"), ("a.rs", "f1", "100755"))),
            Some(Difference::Mode)
        );
        assert_eq!(
            marked.difference_to(&of(("old.rs", "b1", "100644"), ("a.rs", "f1", "100644"))),
            Some(Difference::Path)
        );
        assert!(
            Difference::Baseline
                .phrase()
                .contains("final file is identical")
        );
    }

    #[test]
    fn a_renamed_file_has_another_identity_but_its_earlier_mark_still_finds_it() {
        let before = with_facts(("a.rs", "b1", "100644"), ("a.rs", "f1", "100644"));
        let renamed = with_facts(("a.rs", "b1", "100644"), ("b.rs", "f1", "100644"));
        let renamed = ChangedFile::new(
            FileId::new("renamed"),
            renamed.original().clone(),
            renamed.modified().clone(),
        );
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                before.id().clone(),
                ChangeIdentity::of(&before),
                CoverageSource::Reviewer,
                1,
            )
            .unwrap();
        let now = ChangeIdentity::of(&renamed);
        assert!(matches!(
            coverage.coverage_of(renamed.id(), &now),
            FileCoverage::Earlier(_)
        ));
        let files = [(renamed.id().clone(), now.clone())];
        assert_eq!(
            coverage.needing_another_look(files.iter().map(|(id, change)| (id, change))),
            1
        );
        let (covered, _) = coverage.total(files.iter().map(|(id, change)| (id, change)));
        assert_eq!(covered, 0, "the old mark is not counted in the total");
    }

    #[test]
    fn marking_replaces_the_earlier_mark_unmarking_removes_it_and_a_return_restores_it() {
        let one = file("a.txt", "1\n", "2\n");
        let two = file("a.txt", "1\n", "3\n");
        let (a, b) = (ChangeIdentity::of(&one), ChangeIdentity::of(&two));
        let mark = |coverage: &mut ReviewCoverage, change: &ChangeIdentity, at| {
            coverage
                .mark(
                    CoverageMode::Manual,
                    one.id().clone(),
                    change.clone(),
                    CoverageSource::Reviewer,
                    at,
                )
                .unwrap()
        };
        let mut coverage = record();
        mark(&mut coverage, &a, 1);
        // The change moved on and came back: the first mark counts again.
        assert!(matches!(
            coverage.coverage_of(one.id(), &b),
            FileCoverage::Earlier(_)
        ));
        assert!(matches!(
            coverage.coverage_of(one.id(), &a),
            FileCoverage::Reviewed(_)
        ));
        // Unmarking a file with only an earlier mark removes that mark.
        let removed = coverage.unmark(CoverageMode::Manual, one.id(), &b).unwrap();
        assert_eq!(removed.map(|mark| mark.at()), Some(1));
        assert_eq!(coverage.coverage_of(one.id(), &b), FileCoverage::Unreviewed);
        // Marking the new change replaces the earlier one.
        mark(&mut coverage, &a, 2);
        mark(&mut coverage, &b, 3);
        assert_eq!(coverage.marks().len(), 1);
        assert_eq!(coverage.marks()[0].change(), &b);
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

    fn plugin(title: &str, run: u64) -> CoverageSource {
        CoverageSource::plugin("dev.example.lint", title, run)
    }

    #[test]
    fn a_plugin_source_round_trips_through_its_token_with_odd_titles() {
        for source in [
            plugin("Lint", 1),
            plugin("A title: with : colons / and \u{e9}", 40),
            plugin("Trailing space ", 2),
        ] {
            assert_eq!(CoverageSource::from_token(&source.token()), Some(source));
        }
        for bad in [
            "plugin",
            "plugin\u{1f}x\u{1f}p\u{1f}t",
            "plugin\u{1f}1\u{1f}\u{1f}t",
            "plugin\u{1f}1\u{1f}p\u{1f}",
            "plugin:1:p:t",
            "",
        ] {
            assert_eq!(CoverageSource::from_token(bad), None, "{bad:?}");
        }
        assert_eq!(plugin("Lint", 3).run(), Some(3));
        assert_eq!(CoverageSource::Reviewer.run(), None);
        assert!(plugin("Lint", 3).is_plugin());
    }

    #[test]
    fn the_total_names_every_source_and_counts_a_plugin_once_across_its_runs() {
        let files: Vec<_> = (0..6)
            .map(|n| file(&format!("f{n}.txt"), "1\n", "2\n"))
            .collect();
        let mut coverage = record();
        let sources = [
            CoverageSource::Reviewer,
            CoverageSource::Automatic,
            plugin("Lint", 1),
            plugin("Lint", 2),
            CoverageSource::plugin("dev.example.other", "Other", 1),
        ];
        for (file, source) in files.iter().zip(sources) {
            coverage
                .mark(
                    CoverageMode::Manual,
                    file.id().clone(),
                    ChangeIdentity::of(file),
                    source,
                    7,
                )
                .unwrap();
        }
        let changes: Vec<_> = files.iter().map(ChangeIdentity::of).collect();
        let (covered, by) = coverage.total(files.iter().map(ChangedFile::id).zip(changes.iter()));
        assert_eq!(covered, 5);
        let tallies: Vec<_> = by.iter().map(|count| count.tally.as_str()).collect();
        assert_eq!(
            tallies,
            [
                "1 by you, manually",
                "1 automatically",
                "2 by Lint",
                "1 by Other"
            ]
        );
        assert_eq!(by[2].who, "Lint (plugin, run 1)");
    }

    #[test]
    fn a_plugin_mark_never_replaces_another_sources_mark_but_the_reviewer_may_claim_it() {
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        let mark = |coverage: &mut ReviewCoverage, source| {
            coverage.mark(
                CoverageMode::Manual,
                a.id().clone(),
                change.clone(),
                source,
                9,
            )
        };
        for held in [CoverageSource::Reviewer, CoverageSource::Automatic] {
            let mut coverage = record();
            assert_eq!(mark(&mut coverage, held.clone()), Ok(true));
            assert_eq!(mark(&mut coverage, plugin("Lint", 1)), Ok(false));
            assert_eq!(coverage.marks().len(), 1);
            assert_eq!(coverage.marks()[0].source(), &held);
        }
        let mut coverage = record();
        assert_eq!(mark(&mut coverage, plugin("Lint", 1)), Ok(true));
        assert_eq!(mark(&mut coverage, plugin("Other", 2)), Ok(false));
        assert_eq!(mark(&mut coverage, CoverageSource::Automatic), Ok(false));
        assert_eq!(coverage.marks()[0].source(), &plugin("Lint", 1));
        assert_eq!(mark(&mut coverage, CoverageSource::Reviewer), Ok(true));
        assert_eq!(coverage.marks().len(), 1);
        assert_eq!(coverage.marks()[0].source(), &CoverageSource::Reviewer);
        assert_eq!(
            mark(&mut coverage, CoverageSource::Reviewer),
            Ok(false),
            "the reviewer's own mark is not claimed again"
        );
    }

    #[test]
    fn off_refuses_a_plugin_mark_and_changes_nothing() {
        let a = file("a.txt", "1\n", "2\n");
        let mut coverage = record();
        let before = coverage.clone();
        assert_eq!(
            coverage.mark(
                CoverageMode::Off,
                a.id().clone(),
                ChangeIdentity::of(&a),
                plugin("Lint", 1),
                1
            ),
            Err(CoverageError::Off)
        );
        assert_eq!(coverage, before);
    }

    fn lint_run(run: u64) -> CoverageSource {
        CoverageSource::plugin("dev.example.lint", "Lint", run)
    }

    #[test]
    fn a_change_the_reviewer_unreviewed_is_held_against_plugins_until_allowed() {
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                a.id().clone(),
                change.clone(),
                lint_run(1),
                10,
            )
            .unwrap();
        let removed = coverage
            .unmark_by_reviewer(CoverageMode::Manual, a.id(), &change, 20)
            .unwrap();
        assert!(removed.is_some());
        assert!(coverage.is_held(a.id(), &change));
        assert_eq!(coverage.hold_of(a.id(), &change).unwrap().at(), 20);
        let again = coverage.mark(
            CoverageMode::Manual,
            a.id().clone(),
            change.clone(),
            lint_run(2),
            30,
        );
        assert_eq!(again, Err(CoverageError::Held));
        assert!(coverage.marks().is_empty());
        // The automatic rule is not a plugin: its behaviour is unchanged.
        assert_eq!(
            coverage.mark(
                CoverageMode::Manual,
                a.id().clone(),
                change.clone(),
                CoverageSource::Automatic,
                31,
            ),
            Ok(true)
        );
        assert!(coverage.allow(a.id(), &change));
        assert!(!coverage.allow(a.id(), &change));
    }

    #[test]
    fn unreviewing_a_file_nobody_marked_holds_nothing() {
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        let mut coverage = record();
        let removed = coverage
            .unmark_by_reviewer(CoverageMode::Manual, a.id(), &change, 20)
            .unwrap();
        assert!(removed.is_none());
        assert!(coverage.holds().is_empty());
    }

    #[test]
    fn the_reviewers_own_mark_ends_the_hold_and_another_change_has_none() {
        let before = file("a.txt", "1\n", "2\n");
        let after = file("a.txt", "1\n", "3\n");
        let (old, new) = (ChangeIdentity::of(&before), ChangeIdentity::of(&after));
        let mut coverage = record();
        coverage
            .mark(
                CoverageMode::Manual,
                before.id().clone(),
                old.clone(),
                lint_run(1),
                1,
            )
            .unwrap();
        coverage
            .unmark_by_reviewer(CoverageMode::Manual, before.id(), &old, 2)
            .unwrap();
        assert!(coverage.is_held(before.id(), &old));
        assert!(!coverage.is_held(before.id(), &new), "a different change");
        assert_eq!(
            coverage.mark(
                CoverageMode::Manual,
                before.id().clone(),
                new.clone(),
                lint_run(2),
                3
            ),
            Ok(true),
            "the new change is not held"
        );
        coverage
            .mark(
                CoverageMode::Manual,
                before.id().clone(),
                old.clone(),
                CoverageSource::Reviewer,
                4,
            )
            .unwrap();
        assert!(coverage.holds().is_empty(), "the reviewer marking ends it");
    }

    #[test]
    fn holds_are_bounded_oldest_dropped_and_restore_keeps_them() {
        let mut coverage = record();
        let a = file("a.txt", "1\n", "2\n");
        let change = ChangeIdentity::of(&a);
        for number in 0..(MAX_HOLDS + 3) {
            coverage.hold(
                FileId::new(format!("f{number}")),
                change.clone(),
                number as u64,
            );
        }
        assert_eq!(coverage.holds().len(), MAX_HOLDS);
        assert_eq!(coverage.holds()[0].file().as_str(), "f3");
        let mut restored = record();
        restored.restore_holds(coverage.holds().to_vec());
        assert_eq!(restored.holds(), coverage.holds());
    }

    #[test]
    fn removing_a_plugin_mark_touches_only_that_runs_mark_and_ignores_the_mode() {
        let a = file("a.txt", "1\n", "2\n");
        let b = file("b.txt", "1\n", "2\n");
        let mut coverage = record();
        for (changed, source) in [(&a, lint_run(1)), (&b, CoverageSource::Reviewer)] {
            coverage
                .mark(
                    CoverageMode::Manual,
                    changed.id().clone(),
                    ChangeIdentity::of(changed),
                    source,
                    1,
                )
                .unwrap();
        }
        assert!(
            coverage
                .remove_plugin_mark(b.id(), "dev.example.lint", 1)
                .is_none()
        );
        assert!(
            coverage
                .remove_plugin_mark(a.id(), "dev.example.lint", 2)
                .is_none()
        );
        assert!(
            coverage
                .remove_plugin_mark(a.id(), "dev.example.other", 1)
                .is_none()
        );
        assert!(
            coverage
                .remove_plugin_mark(a.id(), "dev.example.lint", 1)
                .is_some()
        );
        assert_eq!(coverage.marks().len(), 1);
        assert!(coverage.holds().is_empty(), "an undo holds nothing off");
    }
}
