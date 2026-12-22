use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use crate::carry::Carried;
use crate::id::{
    ComparisonId, DraftId, FileId, FindingId, ReviewId, ReviewKey, ReviewSourceId, SnapshotId,
};
use crate::run::{MAX_DETAILED_RUNS, MAX_RUNS, RunRecord, RunUndone};
use crate::{ChangedFile, Comparison, Content, FileSide};
use proofread_comparison::Side;

pub const MAX_FINDING_CHARS: usize = 8_000;

pub const MAX_FINDINGS: usize = 200;

/// The most lines one finding is on. Their text is kept with it, and the draft
/// file is bounded.
pub const MAX_RUN_LINES: usize = 200;

pub const MAX_UNSAVED_PLACES: usize = 50;

pub(crate) const CONTEXT_LINES: usize = 2;

pub(crate) const MAX_LINE_CHARS: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DraftError {
    Empty,
    TooLong,
    Full,
    Missing,
    Unplaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Destination {
    Forge,
    Handoff,
}

impl Destination {
    pub fn token(self) -> &'static str {
        match self {
            Self::Forge => "forge",
            Self::Handoff => "handoff",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "forge" => Some(Self::Forge),
            "handoff" => Some(Self::Handoff),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    NotConfirmed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delivered(BTreeMap<FindingId, Delivery>);

impl Delivered {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn hold(&mut self, id: FindingId, hold: Delivery) {
        let entry = self.0.entry(id).or_insert(hold);
        if hold == Delivery::Sent {
            *entry = Delivery::Sent;
        }
    }

    pub fn of(&self, id: &FindingId) -> Option<Delivery> {
        self.0.get(id).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inclusion {
    In,
    LeftOut,
    Delivered(Delivery),
    Unplaced,
}

pub const MAX_SUMMARY_CHARS: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ComposerPlace {
    Line {
        path: String,
        side: Side,
        /// The first of a run of lines, or `line` itself.
        first: usize,
        line: usize,
    },
    File {
        path: String,
    },
    Change,
    Finding(FindingId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonContext {
    comparison: ComparisonId,
    original: SnapshotId,
    modified: SnapshotId,
    base_revision: String,
    head_revision: String,
}

impl ComparisonContext {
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

    pub fn comparison(&self) -> &ComparisonId {
        &self.comparison
    }

    pub fn original(&self) -> &SnapshotId {
        &self.original
    }

    pub fn modified(&self) -> &SnapshotId {
        &self.modified
    }

    pub fn base_revision(&self) -> &str {
        &self.base_revision
    }

    pub fn head_revision(&self) -> &str {
        &self.head_revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileContext {
    file: FileId,
    path: String,
    old_path: Option<String>,
}

impl FileContext {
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

    pub fn file(&self) -> &FileId {
        &self.file
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }
}

/// The lines `first` to `line`, or the one line when they are the same.
pub fn lines_words(first: usize, line: usize) -> String {
    if first < line {
        format!("lines {first}\u{2013}{line}")
    } else {
        format!("line {line}")
    }
}

/// A line, or a run of them that is placed by its last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineContext {
    side: Side,
    line: usize,
    /// The lines of the run before its last. `before` is what stands above
    /// these.
    above: Vec<String>,
    text: String,
    before: Vec<String>,
    after: Vec<String>,
}

impl LineContext {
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
            above: Vec::new(),
            text: text.into(),
            before,
            after,
        }
    }

    /// Makes the line the last of a run, of which `above` are the others.
    /// `None` when that many lines do not fit above it, or are too many.
    pub fn with_above(mut self, above: Vec<String>) -> Option<Self> {
        if above.len() >= self.line || above.len() >= MAX_RUN_LINES {
            return None;
        }
        self.above = above;
        Some(self)
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The one-based line number at the time of writing; of a run, the last.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The first line of the run, which is [`Self::line`] for one line.
    pub fn first(&self) -> usize {
        self.line - self.above.len()
    }

    /// The text of the line; of a run, the last.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn above(&self) -> &[String] {
        &self.above
    }

    /// The text of every line, in order.
    pub fn run(&self) -> impl Iterator<Item = &str> {
        self.above
            .iter()
            .map(String::as_str)
            .chain([self.text.as_str()])
    }

    /// What it said, in one line: of a run, its first and its last line.
    pub fn said(&self) -> String {
        match self.above.first() {
            Some(first) => format!("{} \u{2026} {}", first.trim_end(), self.text.trim_start()),
            None => self.text.clone(),
        }
    }

    pub fn before(&self) -> &[String] {
        &self.before
    }

    pub fn after(&self) -> &[String] {
        &self.after
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FindingTarget {
    Comparison,
    File(FileContext),
    Line(FileContext, LineContext),
}

impl FindingTarget {
    pub fn file(comparison: &Comparison, file: &FileId) -> Option<Self> {
        comparison
            .file(file)
            .map(|changed| Self::File(FileContext::of(changed)))
    }

    pub fn line(comparison: &Comparison, file: &FileId, side: Side, line: usize) -> Option<Self> {
        Self::lines(comparison, file, side, line..=line)
    }

    /// `None` for lines the side does not have, and for more than
    /// [`MAX_RUN_LINES`].
    pub fn lines(
        comparison: &Comparison,
        file: &FileId,
        side: Side,
        run: RangeInclusive<usize>,
    ) -> Option<Self> {
        let (first, line) = run.into_inner();
        let changed = comparison.file(file)?;
        let content = match side {
            Side::Original => changed.original(),
            Side::Modified => changed.modified(),
        };
        let lines = text_lines(content)?;
        let index = line.checked_sub(1).filter(|index| *index < lines.len())?;
        let start = first.checked_sub(1).filter(|start| *start <= index)?;
        if index - start >= MAX_RUN_LINES {
            return None;
        }
        let clip = |text: &str| text.chars().take(MAX_LINE_CHARS).collect::<String>();
        let before = lines[start.saturating_sub(CONTEXT_LINES)..start]
            .iter()
            .map(|text| clip(text))
            .collect();
        let above = lines[start..index].iter().map(|text| clip(text)).collect();
        let after = lines[index + 1..(index + 1 + CONTEXT_LINES).min(lines.len())]
            .iter()
            .map(|text| clip(text))
            .collect();
        Some(Self::Line(
            FileContext::of(changed),
            LineContext::new(side, line, clip(lines[index]), before, after).with_above(above)?,
        ))
    }

    pub fn file_context(&self) -> Option<&FileContext> {
        match self {
            Self::Comparison => None,
            Self::File(file) | Self::Line(file, _) => Some(file),
        }
    }
}

pub(crate) fn text_lines(side: &FileSide) -> Option<Vec<&str>> {
    match side.version()?.content() {
        Content::Text(text) => Some(text.lines().collect()),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    id: FindingId,
    text: String,
    written_against: ComparisonContext,
    target: FindingTarget,
    pub(crate) carried: Option<Carried>,
    origin: Option<FindingOrigin>,
    edited_by_reviewer: bool,
}

pub const MAX_KEY_CHARS: usize = 128;

const MAX_CONTRIBUTED: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindingOrigin {
    plugin: String,
    title: String,
    run: u64,
    key: String,
    at: u64,
}

impl FindingOrigin {
    pub fn new(
        plugin: impl Into<String>,
        title: impl Into<String>,
        run: u64,
        key: impl Into<String>,
        at: u64,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            title: title.into(),
            run,
            key: key.into(),
            at,
        }
    }

    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn run(&self) -> u64 {
        self.run
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// When it was contributed, in seconds since the Unix epoch.
    pub fn at(&self) -> u64 {
        self.at
    }
}

impl Finding {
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
            origin: None,
            edited_by_reviewer: false,
        })
    }

    pub fn with_origin(mut self, origin: FindingOrigin, edited_by_reviewer: bool) -> Self {
        self.origin = Some(origin);
        self.edited_by_reviewer = edited_by_reviewer;
        self
    }

    pub fn with_carried(mut self, carried: Carried) -> Self {
        self.carried = Some(carried);
        self
    }

    pub fn origin(&self) -> Option<&FindingOrigin> {
        self.origin.as_ref()
    }

    pub fn edited_by_reviewer(&self) -> bool {
        self.edited_by_reviewer
    }

    pub fn id(&self) -> &FindingId {
        &self.id
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn written_against(&self) -> &ComparisonContext {
        &self.written_against
    }

    pub fn target(&self) -> &FindingTarget {
        &self.target
    }
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewDraft {
    id: DraftId,
    source: ReviewSourceId,
    review: ReviewId,
    pub(crate) findings: Vec<Finding>,
    next: u64,
    pub(crate) left_out: BTreeMap<Destination, BTreeSet<FindingId>>,
    send_again: BTreeSet<FindingId>,
    /// When each finding was last handed off (seconds since the epoch).
    handed_off: BTreeMap<FindingId, u64>,
    hand_again: BTreeSet<FindingId>,
    summaries: BTreeMap<Destination, String>,
    next_run: u64,
    runs: Vec<RunRecord>,
    contributed: Vec<(String, String)>,
    unsaved: Vec<(ComposerPlace, String)>,
}

impl ReviewDraft {
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self {
            id: DraftId::new(format!("{}\u{1f}{}", source.as_str(), review.as_str())),
            source,
            review,
            findings: Vec::new(),
            next: 1,
            left_out: BTreeMap::new(),
            send_again: BTreeSet::new(),
            handed_off: BTreeMap::new(),
            hand_again: BTreeSet::new(),
            summaries: BTreeMap::new(),
            next_run: 1,
            runs: Vec::new(),
            contributed: Vec::new(),
            unsaved: Vec::new(),
        }
    }

    pub fn restore(
        source: ReviewSourceId,
        review: ReviewId,
        next: u64,
        findings: Vec<Finding>,
    ) -> Self {
        let mut draft = Self::new(source, review);
        draft.findings = findings.into_iter().take(MAX_FINDINGS).collect();
        draft.next = next.max(1);
        let keys: Vec<(String, String)> = draft
            .findings
            .iter()
            .filter_map(|finding| finding.origin())
            .map(|origin| (origin.plugin.clone(), origin.key.clone()))
            .collect();
        for key in keys {
            draft.remember_contribution(key);
        }
        draft
    }

    fn remember_contribution(&mut self, key: (String, String)) {
        if !self.contributed.contains(&key) {
            if self.contributed.len() >= MAX_CONTRIBUTED {
                self.contributed.remove(0);
            }
            self.contributed.push(key);
        }
    }

    pub fn add_contributed(
        &mut self,
        text: impl Into<String>,
        written_against: ComparisonContext,
        target: FindingTarget,
        origin: FindingOrigin,
    ) -> Result<FindingId, DraftError> {
        let key = (origin.plugin.clone(), origin.key.clone());
        let id = self.add(text, written_against, target)?;
        if let Some(finding) = self.findings.iter_mut().find(|finding| finding.id == id) {
            finding.origin = Some(origin);
        }
        self.remember_contribution(key);
        Ok(id)
    }

    pub fn has_contribution(&self, plugin: &str, key: &str) -> bool {
        self.contributed
            .iter()
            .any(|(held_plugin, held_key)| held_plugin == plugin && held_key == key)
    }

    pub fn saved_contributions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.contributed
            .iter()
            .map(|(plugin, key)| (plugin.as_str(), key.as_str()))
    }

    pub fn restore_contributions(&mut self, keys: impl IntoIterator<Item = (String, String)>) {
        for key in keys {
            self.remember_contribution(key);
        }
    }

    pub fn take_run_number(&mut self) -> u64 {
        let number = self.next_run;
        self.next_run += 1;
        number
    }

    pub fn next_run_number(&self) -> u64 {
        self.next_run
    }

    pub fn restore_runs(&mut self, next: u64, runs: Vec<RunRecord>) {
        let highest = runs.iter().map(RunRecord::number).max().unwrap_or(0);
        self.next_run = next.max(highest.saturating_add(1)).max(1);
        self.runs = runs.into_iter().rev().take(MAX_RUNS).rev().collect();
        self.drop_old_details();
    }

    pub fn record_run(&mut self, record: RunRecord) {
        self.next_run = self.next_run.max(record.number.saturating_add(1));
        self.runs.retain(|held| held.number != record.number);
        self.runs.push(record);
        let excess = self.runs.len().saturating_sub(MAX_RUNS);
        self.runs.drain(..excess);
        self.drop_old_details();
    }

    fn drop_old_details(&mut self) {
        let old = self.runs.len().saturating_sub(MAX_DETAILED_RUNS);
        for run in &mut self.runs[..old] {
            run.effects = None;
            run.effects_omitted = 0;
        }
    }

    pub fn mark_run_undone(&mut self, number: u64, undone: RunUndone) -> bool {
        match self.runs.iter_mut().find(|run| run.number == number) {
            Some(run) if run.undone.is_none() => {
                run.undone = Some(undone);
                true
            }
            _ => false,
        }
    }

    pub fn contributed_finding(&self, plugin: &str, key: &str) -> Option<&Finding> {
        self.findings.iter().find(|finding| {
            finding
                .origin()
                .is_some_and(|origin| origin.plugin == plugin && origin.key == key)
        })
    }

    pub fn revise_contributed(
        &mut self,
        id: &FindingId,
        text: impl Into<String>,
        written_against: ComparisonContext,
        target: FindingTarget,
        origin: FindingOrigin,
    ) -> Result<(), DraftError> {
        let text = checked_text(text.into())?;
        let finding = self
            .findings
            .iter_mut()
            .find(|finding| finding.id() == id && finding.origin.is_some())
            .ok_or(DraftError::Missing)?;
        finding.text = text;
        finding.written_against = written_against;
        finding.target = target;
        finding.carried = None;
        finding.origin = Some(origin);
        finding.edited_by_reviewer = false;
        Ok(())
    }

    pub fn withdraw_contributed(&mut self, id: &FindingId) -> Option<Finding> {
        let finding = self.finding(id)?;
        let origin = finding.origin()?.clone();
        let removed = self.remove(id)?;
        self.forget_contribution(&origin.plugin, &origin.key);
        Some(removed)
    }

    pub fn forget_contribution(&mut self, plugin: &str, key: &str) {
        self.contributed
            .retain(|(held_plugin, held_key)| !(held_plugin == plugin && held_key == key));
    }

    pub fn put_back(&mut self, finding: Finding) -> Result<(), DraftError> {
        if self.findings.len() >= MAX_FINDINGS {
            return Err(DraftError::Full);
        }
        if self.finding(finding.id()).is_some() {
            return Err(DraftError::Missing);
        }
        let number = |finding: &Finding| {
            finding
                .id()
                .as_str()
                .strip_prefix("finding-")
                .and_then(|number| number.parse::<u64>().ok())
        };
        if let Some(origin) = finding.origin().cloned() {
            self.remember_contribution((origin.plugin, origin.key));
        }
        let at = number(&finding).map_or(self.findings.len(), |mine| {
            self.findings
                .iter()
                .position(|held| number(held).is_some_and(|theirs| theirs > mine))
                .unwrap_or(self.findings.len())
        });
        self.findings.insert(at, finding);
        Ok(())
    }

    pub fn put_back_revised(&mut self, before: Finding) -> Result<(), DraftError> {
        let held = self
            .findings
            .iter_mut()
            .find(|held| held.id() == before.id())
            .ok_or(DraftError::Missing)?;
        *held = before;
        Ok(())
    }

    pub fn runs(&self) -> &[RunRecord] {
        &self.runs
    }

    pub fn run(&self, number: u64) -> Option<&RunRecord> {
        self.runs.iter().find(|run| run.number == number)
    }

    pub fn id(&self) -> &DraftId {
        &self.id
    }

    pub fn source(&self) -> &ReviewSourceId {
        &self.source
    }

    pub fn review(&self) -> &ReviewId {
        &self.review
    }

    pub fn key(&self) -> ReviewKey {
        ReviewKey::new(self.source.clone(), self.review.clone())
    }

    pub fn next_sequence(&self) -> u64 {
        self.next
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    pub fn finding(&self, id: &FindingId) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.id() == id)
    }

    pub fn findings_in_file<'a>(&'a self, file: &'a FileId) -> impl Iterator<Item = &'a Finding> {
        self.findings.iter().filter(move |finding| {
            finding
                .target()
                .file_context()
                .is_some_and(|context| context.file() == file)
        })
    }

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
            origin: None,
            edited_by_reviewer: false,
        });
        Ok(id)
    }

    pub fn edit(&mut self, id: &FindingId, text: impl Into<String>) -> Result<(), DraftError> {
        let text = checked_text(text.into())?;
        let finding = self
            .findings
            .iter_mut()
            .find(|finding| finding.id() == id)
            .ok_or(DraftError::Missing)?;
        if finding.text != text {
            if finding.origin.is_some() {
                finding.edited_by_reviewer = true;
            }
            self.handed_off.remove(id);
        }
        finding.text = text;
        Ok(())
    }

    pub fn remove(&mut self, id: &FindingId) -> Option<Finding> {
        let index = self
            .findings
            .iter()
            .position(|finding| finding.id() == id)?;
        for left in self.left_out.values_mut() {
            left.remove(id);
        }
        self.send_again.remove(id);
        self.handed_off.remove(id);
        self.hand_again.remove(id);
        self.unsaved
            .retain(|(place, _)| place != &ComposerPlace::Finding(id.clone()));
        Some(self.findings.remove(index))
    }

    pub fn inclusion(
        &self,
        destination: Destination,
        id: &FindingId,
        held: &Delivered,
    ) -> Option<Inclusion> {
        let finding = self.finding(id)?;
        if destination == Destination::Forge && finding.is_unmatched() {
            return Some(Inclusion::Unplaced);
        }
        if self
            .left_out
            .get(&destination)
            .is_some_and(|left| left.contains(id))
        {
            return Some(Inclusion::LeftOut);
        }
        if destination == Destination::Handoff
            && self.handed_off.contains_key(id)
            && !self.hand_again.contains(id)
        {
            return Some(Inclusion::LeftOut);
        }
        if destination == Destination::Forge
            && let Some(hold) = held.of(id)
            && !self.send_again.contains(id)
        {
            return Some(Inclusion::Delivered(hold));
        }
        Some(Inclusion::In)
    }

    pub fn is_selected(&self, destination: Destination, id: &FindingId, held: &Delivered) -> bool {
        self.inclusion(destination, id, held) == Some(Inclusion::In)
    }

    pub fn selected(&self, destination: Destination, held: &Delivered) -> Vec<&Finding> {
        self.findings
            .iter()
            .filter(|finding| self.is_selected(destination, finding.id(), held))
            .collect()
    }

    pub fn leave_out(
        &mut self,
        destination: Destination,
        id: &FindingId,
    ) -> Result<(), DraftError> {
        self.finding(id).ok_or(DraftError::Missing)?;
        self.send_again.remove(id);
        self.hand_again.remove(id);
        self.left_out
            .entry(destination)
            .or_default()
            .insert(id.clone());
        Ok(())
    }

    pub fn put_in(
        &mut self,
        destination: Destination,
        id: &FindingId,
        held: &Delivered,
    ) -> Result<(), DraftError> {
        let finding = self.finding(id).ok_or(DraftError::Missing)?;
        if destination == Destination::Forge && finding.is_unmatched() {
            return Err(DraftError::Unplaced);
        }
        if let Some(left) = self.left_out.get_mut(&destination) {
            left.remove(id);
        }
        if destination == Destination::Forge && held.of(id).is_some() {
            self.send_again.insert(id.clone());
        }
        if destination == Destination::Handoff && self.handed_off.contains_key(id) {
            self.hand_again.insert(id.clone());
        }
        Ok(())
    }

    pub fn mark_handed_off(&mut self, ids: &[FindingId], at: u64) {
        for id in ids {
            if self.finding(id).is_some() {
                self.handed_off.insert(id.clone(), at);
                self.hand_again.remove(id);
            }
        }
    }

    pub fn settle_hand_again(&mut self) {
        self.hand_again.clear();
    }

    pub fn handed_off_at(&self, id: &FindingId) -> Option<u64> {
        self.handed_off.get(id).copied()
    }

    pub fn saved_handed_off(&self) -> impl Iterator<Item = (&FindingId, u64)> {
        self.handed_off.iter().map(|(id, at)| (id, *at))
    }

    pub fn restore_handed_off(&mut self, handed: impl IntoIterator<Item = (FindingId, u64)>) {
        for (id, at) in handed {
            self.mark_handed_off(std::slice::from_ref(&id), at);
        }
    }

    pub fn settle_send_again(&mut self, ids: &[FindingId]) {
        for id in ids {
            self.send_again.remove(id);
        }
    }

    pub fn summary(&self, destination: Destination) -> &str {
        self.summaries.get(&destination).map_or("", String::as_str)
    }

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

    pub fn unsaved(&self, place: &ComposerPlace) -> Option<&str> {
        self.unsaved
            .iter()
            .find(|(held, _)| held == place)
            .map(|(_, text)| text.as_str())
    }

    pub fn unsaved_places(&self) -> impl Iterator<Item = (&ComposerPlace, &str)> {
        self.unsaved
            .iter()
            .map(|(place, text)| (place, text.as_str()))
    }

    pub fn keep_unsaved(
        &mut self,
        place: ComposerPlace,
        text: impl Into<String>,
    ) -> Result<(), DraftError> {
        let text = text.into();
        if text.trim().is_empty() {
            self.discard_unsaved(&place);
            return Ok(());
        }
        if text.chars().count() > MAX_SUMMARY_CHARS {
            return Err(DraftError::TooLong);
        }
        if let Some(held) = self.unsaved.iter_mut().find(|(held, _)| *held == place) {
            held.1 = text;
            return Ok(());
        }
        if self.unsaved.len() >= MAX_UNSAVED_PLACES {
            return Err(DraftError::Full);
        }
        self.unsaved.push((place, text));
        Ok(())
    }

    pub fn discard_unsaved(&mut self, place: &ComposerPlace) {
        self.unsaved.retain(|(held, _)| held != place);
    }

    pub fn restore_unsaved(&mut self, kept: impl IntoIterator<Item = (ComposerPlace, String)>) {
        for (place, text) in kept {
            if let ComposerPlace::Finding(id) = &place
                && self.finding(id).is_none()
            {
                continue;
            }
            let _ = self.keep_unsaved(place, text);
        }
    }

    pub fn saved_left_out(&self) -> impl Iterator<Item = (Destination, &BTreeSet<FindingId>)> {
        self.left_out
            .iter()
            .filter(|(_, left)| !left.is_empty())
            .map(|(destination, left)| (*destination, left))
    }

    pub fn saved_summaries(&self) -> impl Iterator<Item = (Destination, &str)> {
        self.summaries
            .iter()
            .map(|(destination, text)| (*destination, text.as_str()))
    }

    pub fn restore_submission(
        &mut self,
        left_out: impl IntoIterator<Item = (Destination, Vec<FindingId>)>,
        summaries: impl IntoIterator<Item = (Destination, String)>,
    ) {
        for (destination, ids) in left_out {
            for id in ids {
                let _ = self.leave_out(destination, &id);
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
    use crate::{
        ChangedFile, Comparison, Content, FileId, FileSide, ReviewId, ReviewSourceId, Snapshot,
        SnapshotId,
    };
    use crate::{ComparisonId, RunEffect};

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
    fn a_run_is_placed_by_its_last_line_and_keeps_the_text_of_every_line() {
        let run = |lines| {
            FindingTarget::lines(
                &comparison(),
                &FileId::new("src/a.txt"),
                Side::Modified,
                lines,
            )
        };
        let Some(FindingTarget::Line(_, line)) = run(3..=5) else {
            panic!("a line target");
        };
        assert_eq!((line.first(), line.line()), (3, 5));
        assert_eq!(line.run().collect::<Vec<_>>(), ["THREE", "four", "five"]);
        assert_eq!(line.before(), ["one", "two"]);
        assert_eq!(line.after(), ["six", "seven"]);
        assert_eq!(line.said(), "THREE \u{2026} five");
        assert!(run(0..=2).is_none());
        assert!(run(6..=8).is_none(), "the file has seven lines");
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = run(5..=3);
        assert!(backwards.is_none());
    }

    #[test]
    fn a_run_is_bounded() {
        let text = "x\n".repeat(MAX_RUN_LINES + 1);
        let long = Comparison::new(
            ComparisonId::new("long"),
            Snapshot::new(SnapshotId::new("o"), "base"),
            Snapshot::new(SnapshotId::new("m"), "head"),
            [ChangedFile::new(
                FileId::new("f"),
                FileSide::Missing,
                FileSide::present("f", Content::text(text)),
            )],
        );
        let run =
            |lines| FindingTarget::lines(&long, &FileId::new("f"), Side::Modified, lines).is_some();
        assert!(run(2..=MAX_RUN_LINES + 1));
        assert!(!run(1..=MAX_RUN_LINES + 1));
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

    fn origin(run: u64, key: &str) -> FindingOrigin {
        FindingOrigin::new("dev.example.lint", "Lint", run, key, 1_000)
    }

    #[test]
    fn a_contributed_finding_is_attributed_private_and_selected_like_any_other() {
        let mut draft = draft();
        let own = draft
            .add("mine", context(), FindingTarget::Comparison)
            .unwrap();
        let theirs = draft
            .add_contributed(
                "from the linter",
                context(),
                FindingTarget::Comparison,
                origin(2, "k1"),
            )
            .unwrap();
        assert_eq!(draft.finding(&own).unwrap().origin(), None);
        let found = draft.finding(&theirs).unwrap();
        assert_eq!(found.origin().unwrap().title(), "Lint");
        assert_eq!(found.origin().unwrap().run(), 2);
        assert_eq!(found.origin().unwrap().key(), "k1");
        assert!(!found.edited_by_reviewer());
        for destination in [Destination::Forge, Destination::Handoff] {
            assert_eq!(draft.selected(destination, &Delivered::none()).len(), 2);
            assert!(draft.is_selected(destination, &theirs, &Delivered::none()));
        }
        assert!(draft.has_contribution("dev.example.lint", "k1"));
        assert!(!draft.has_contribution("dev.example.other", "k1"));
    }

    #[test]
    fn editing_a_contributed_finding_marks_it_edited_and_keeps_the_origin() {
        let mut draft = draft();
        let id = draft
            .add_contributed(
                "from the linter",
                context(),
                FindingTarget::Comparison,
                origin(1, "k"),
            )
            .unwrap();
        draft.edit(&id, "from the linter").unwrap();
        assert!(
            !draft.finding(&id).unwrap().edited_by_reviewer(),
            "same words"
        );
        draft.edit(&id, "my version").unwrap();
        let finding = draft.finding(&id).unwrap();
        assert!(finding.edited_by_reviewer());
        assert_eq!(finding.origin().unwrap().run(), 1);
        let own = draft
            .add("mine", context(), FindingTarget::Comparison)
            .unwrap();
        draft.edit(&own, "still mine").unwrap();
        assert!(!draft.finding(&own).unwrap().edited_by_reviewer());
    }

    #[test]
    fn a_removed_contribution_is_remembered_so_a_rerun_does_not_bring_it_back() {
        let mut draft = draft();
        let id = draft
            .add_contributed("x", context(), FindingTarget::Comparison, origin(1, "k"))
            .unwrap();
        draft.remove(&id);
        assert!(draft.findings().is_empty());
        assert!(draft.has_contribution("dev.example.lint", "k"));
    }

    #[test]
    fn run_numbers_are_never_reused_and_records_are_bounded_newest_kept() {
        let mut draft = draft();
        assert_eq!(draft.take_run_number(), 1);
        assert_eq!(draft.take_run_number(), 2);
        let record = |number: u64| RunRecord {
            number,
            plugin: "p".into(),
            title: "P".into(),
            analyzer: "a".into(),
            started: 1,
            finished: 2,
            comparison: ComparisonId::new("c"),
            base_revision: "b".into(),
            head_revision: "h".into(),
            outcome: crate::RunOutcome::Applied,
            findings_added: 0,
            findings_kept: 0,
            findings_refused: 0,
            marks_recorded: 0,
            marks_present: 0,
            marks_refused_off: 0,
            notes: Vec::new(),
            findings_updated: 0,
            findings_withdrawn: 0,
            findings_left: 0,
            marks_held: 0,
            effects: Some(vec![RunEffect::LeftUnreviewed {
                file: FileId::new("f"),
                path: "f".into(),
            }]),
            effects_omitted: 0,
            undone: None,
        };
        for number in 1..=(MAX_RUNS as u64 + 5) {
            draft.record_run(record(number));
        }
        assert_eq!(draft.runs().len(), MAX_RUNS);
        assert_eq!(draft.runs()[0].number(), 6);
        assert!(draft.run(1).is_none());
        assert_eq!(draft.take_run_number(), MAX_RUNS as u64 + 6);
        let mut restored = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        restored.restore_runs(1, draft.runs().to_vec());
        assert_eq!(
            restored.next_run_number(),
            MAX_RUNS as u64 + 6,
            "never below a record"
        );
    }

    fn contributed(draft: &mut ReviewDraft, text: &str, key: &str) -> FindingId {
        draft
            .add_contributed(text, context(), FindingTarget::Comparison, origin(1, key))
            .unwrap()
    }

    #[test]
    fn a_contributed_finding_is_found_by_plugin_and_key_and_revised_in_place() {
        let mut draft = draft();
        let id = contributed(&mut draft, "first words", "k");
        assert_eq!(
            draft
                .contributed_finding("dev.example.lint", "k")
                .map(Finding::id),
            Some(&id)
        );
        assert!(
            draft
                .contributed_finding("dev.example.other", "k")
                .is_none()
        );
        let c = comparison();
        let place = FindingTarget::file(&c, &FileId::new("src/a.txt")).unwrap();
        draft
            .revise_contributed(
                &id,
                "second words",
                context(),
                place.clone(),
                origin(2, "k"),
            )
            .unwrap();
        let found = draft.finding(&id).unwrap();
        assert_eq!(found.text(), "second words");
        assert_eq!(found.target(), &place);
        assert_eq!(found.origin().unwrap().run(), 2);
        assert!(!found.edited_by_reviewer());
        let own = draft
            .add("mine", context(), FindingTarget::Comparison)
            .unwrap();
        assert_eq!(
            draft.revise_contributed(
                &own,
                "x",
                context(),
                FindingTarget::Comparison,
                origin(2, "k")
            ),
            Err(DraftError::Missing),
            "the reviewer's own finding is never revised"
        );
    }

    #[test]
    fn a_withdrawn_finding_may_be_contributed_again_and_put_back_as_it_was() {
        let mut draft = draft();
        let first = contributed(&mut draft, "one", "k1");
        let second = contributed(&mut draft, "two", "k2");
        let own = draft
            .add("mine", context(), FindingTarget::Comparison)
            .unwrap();
        assert!(
            draft.withdraw_contributed(&own).is_none(),
            "never the reviewer's own"
        );
        let gone = draft.withdraw_contributed(&first).unwrap();
        assert!(!draft.has_contribution("dev.example.lint", "k1"));
        assert!(draft.has_contribution("dev.example.lint", "k2"));
        assert_eq!(draft.findings().len(), 2);
        draft.put_back(gone.clone()).unwrap();
        assert!(draft.has_contribution("dev.example.lint", "k1"));
        let order: Vec<&FindingId> = draft.findings().iter().map(Finding::id).collect();
        assert_eq!(order, vec![&first, &second, &own], "back in its place");
        assert_eq!(draft.put_back(gone), Err(DraftError::Missing), "not twice");
    }

    #[test]
    fn a_revised_finding_goes_back_to_what_it_was() {
        let mut draft = draft();
        let id = contributed(&mut draft, "one", "k");
        let before = draft.finding(&id).unwrap().clone();
        draft
            .revise_contributed(
                &id,
                "two",
                context(),
                FindingTarget::Comparison,
                origin(2, "k"),
            )
            .unwrap();
        draft.put_back_revised(before.clone()).unwrap();
        assert_eq!(draft.finding(&id), Some(&before));
        assert_eq!(draft.put_back_revised(before.clone()), Ok(()));
        draft.remove(&id);
        assert_eq!(draft.put_back_revised(before), Err(DraftError::Missing));
    }

    fn written(draft: &mut ReviewDraft, words: &str) -> FindingId {
        draft
            .add(words, context(), FindingTarget::Comparison)
            .unwrap()
    }

    fn ids(found: Vec<&Finding>) -> Vec<&str> {
        found
            .into_iter()
            .map(|finding| finding.id().as_str())
            .collect()
    }

    #[test]
    fn a_finding_just_written_is_in_every_selection() {
        let mut draft = draft();
        let id = written(&mut draft, "new");
        for destination in [Destination::Forge, Destination::Handoff] {
            assert_eq!(
                draft.inclusion(destination, &id, &Delivered::none()),
                Some(Inclusion::In)
            );
            assert_eq!(draft.selected(destination, &Delivered::none()).len(), 1);
        }
        assert_eq!(
            draft.inclusion(
                Destination::Forge,
                &FindingId::new("nope"),
                &Delivered::none()
            ),
            None
        );
    }

    #[test]
    fn leaving_a_finding_out_is_per_destination_and_putting_it_back_undoes_it() {
        let mut draft = draft();
        let kept = written(&mut draft, "kept");
        let out = written(&mut draft, "out");
        let none = Delivered::none();
        draft.leave_out(Destination::Forge, &out).unwrap();
        assert_eq!(
            draft.inclusion(Destination::Forge, &out, &none),
            Some(Inclusion::LeftOut)
        );
        assert_eq!(
            ids(draft.selected(Destination::Forge, &none)),
            [kept.as_str()]
        );
        assert_eq!(
            draft.selected(Destination::Handoff, &none).len(),
            2,
            "the other destination is not changed"
        );
        assert_eq!(draft.saved_left_out().count(), 1);
        draft.put_in(Destination::Forge, &out, &none).unwrap();
        assert_eq!(draft.selected(Destination::Forge, &none).len(), 2);
        assert_eq!(draft.saved_left_out().count(), 0);
        draft.leave_out(Destination::Handoff, &out).unwrap();
        assert_eq!(draft.selected(Destination::Forge, &none).len(), 2);
        assert_eq!(draft.selected(Destination::Handoff, &none).len(), 1);
        draft.remove(&out).unwrap();
        assert_eq!(draft.saved_left_out().count(), 0, "removing forgets it");
        assert_eq!(
            draft.leave_out(Destination::Forge, &out),
            Err(DraftError::Missing)
        );
        assert_eq!(
            draft.put_in(Destination::Forge, &out, &none),
            Err(DraftError::Missing)
        );
    }

    #[test]
    fn a_handed_off_finding_is_out_of_the_handoff_selection_until_put_in_on_purpose() {
        let mut draft = draft();
        let given = written(&mut draft, "given");
        let fresh = written(&mut draft, "fresh");
        let none = Delivered::none();
        draft.mark_handed_off(std::slice::from_ref(&given), 1_700_000_000);
        assert_eq!(draft.handed_off_at(&given), Some(1_700_000_000));
        assert_eq!(draft.handed_off_at(&fresh), None);
        assert_eq!(
            ids(draft.selected(Destination::Handoff, &none)),
            [fresh.as_str()]
        );
        assert!(
            draft.is_selected(Destination::Forge, &given, &none),
            "the forge's selection does not care what an agent was given"
        );
        draft.put_in(Destination::Handoff, &given, &none).unwrap();
        assert!(draft.is_selected(Destination::Handoff, &given, &none));
        draft.mark_handed_off(std::slice::from_ref(&given), 1_700_000_100);
        assert!(!draft.is_selected(Destination::Handoff, &given, &none));
        assert_eq!(draft.handed_off_at(&given), Some(1_700_000_100));
        draft.edit(&given, "given").unwrap();
        assert_eq!(draft.handed_off_at(&given), Some(1_700_000_100));
        draft.edit(&given, "given, reworded").unwrap();
        assert_eq!(draft.handed_off_at(&given), None);
        assert!(draft.is_selected(Destination::Handoff, &given, &none));
        draft.mark_handed_off(std::slice::from_ref(&given), 1_700_000_200);
        draft.remove(&given);
        assert_eq!(draft.saved_handed_off().count(), 0);
    }

    #[test]
    fn a_sent_finding_is_out_of_the_forge_selection_until_put_in_on_purpose() {
        let mut draft = draft();
        let sent = written(&mut draft, "sent");
        let fresh = written(&mut draft, "fresh");
        let mut held = Delivered::none();
        held.hold(sent.clone(), Delivery::Sent);
        assert_eq!(
            draft.inclusion(Destination::Forge, &sent, &held),
            Some(Inclusion::Delivered(Delivery::Sent))
        );
        assert_eq!(
            ids(draft.selected(Destination::Forge, &held)),
            [fresh.as_str()]
        );
        assert!(
            draft.is_selected(Destination::Handoff, &sent, &held),
            "a handoff records no delivery, so a sent finding is in it"
        );
        draft.put_in(Destination::Forge, &sent, &held).unwrap();
        assert!(draft.is_selected(Destination::Forge, &sent, &held));
        assert_eq!(
            draft.saved_left_out().count(),
            0,
            "sending again is not saved"
        );
        draft.settle_send_again(std::slice::from_ref(&sent));
        assert_eq!(
            draft.inclusion(Destination::Forge, &sent, &held),
            Some(Inclusion::Delivered(Delivery::Sent))
        );
        draft.put_in(Destination::Forge, &sent, &held).unwrap();
        draft.leave_out(Destination::Forge, &sent).unwrap();
        assert_eq!(
            draft.inclusion(Destination::Forge, &sent, &held),
            Some(Inclusion::LeftOut)
        );
    }

    #[test]
    fn a_finding_in_a_not_confirmed_attempt_is_held_until_the_attempt_is_settled() {
        let mut draft = draft();
        let unsure = written(&mut draft, "unsure");
        let mut held = Delivered::none();
        held.hold(unsure.clone(), Delivery::NotConfirmed);
        assert_eq!(
            draft.inclusion(Destination::Forge, &unsure, &held),
            Some(Inclusion::Delivered(Delivery::NotConfirmed))
        );
        assert!(draft.selected(Destination::Forge, &held).is_empty());
        assert!(draft.is_selected(Destination::Forge, &unsure, &Delivered::none()));
        held.hold(unsure.clone(), Delivery::Sent);
        held.hold(unsure.clone(), Delivery::NotConfirmed);
        assert_eq!(held.of(&unsure), Some(Delivery::Sent));
    }

    #[test]
    fn words_not_yet_saved_are_kept_per_place_until_discarded() {
        let mut draft = draft();
        let line = ComposerPlace::Line {
            path: "src/a.txt".into(),
            side: Side::Modified,
            first: 3,
            line: 3,
        };
        let file = ComposerPlace::File {
            path: "src/a.txt".into(),
        };
        assert_eq!(draft.unsaved(&line), None);

        draft.keep_unsaved(line.clone(), "half a thought").unwrap();
        draft.keep_unsaved(file.clone(), "about the file").unwrap();
        draft
            .keep_unsaved(ComposerPlace::Change, "overall")
            .unwrap();
        assert_eq!(draft.unsaved(&line), Some("half a thought"));
        assert_eq!(draft.unsaved(&file), Some("about the file"));
        assert_eq!(draft.unsaved(&ComposerPlace::Change), Some("overall"));
        assert_eq!(draft.unsaved_places().count(), 3);
        assert!(
            draft.findings().is_empty(),
            "words not saved are no finding"
        );

        draft.keep_unsaved(line.clone(), "a whole thought").unwrap();
        assert_eq!(draft.unsaved(&line), Some("a whole thought"));
        assert_eq!(draft.unsaved_places().count(), 3);

        draft.keep_unsaved(file.clone(), " \n ").unwrap();
        assert_eq!(draft.unsaved(&file), None);

        draft.discard_unsaved(&line);
        assert_eq!(draft.unsaved(&line), None);
        assert_eq!(draft.unsaved_places().count(), 1);
    }

    #[test]
    fn unsaved_words_are_bounded_and_the_edit_of_a_removed_finding_goes_with_it() {
        let mut draft = draft();
        let long = "x".repeat(MAX_SUMMARY_CHARS + 1);
        assert_eq!(
            draft.keep_unsaved(ComposerPlace::Change, long),
            Err(DraftError::TooLong)
        );
        for line in 1..=MAX_UNSAVED_PLACES {
            draft
                .keep_unsaved(
                    ComposerPlace::Line {
                        path: "f".into(),
                        side: Side::Modified,
                        first: line,
                        line,
                    },
                    "w",
                )
                .unwrap();
        }
        assert_eq!(
            draft.keep_unsaved(ComposerPlace::Change, "one more"),
            Err(DraftError::Full)
        );
        draft
            .keep_unsaved(
                ComposerPlace::Line {
                    path: "f".into(),
                    side: Side::Modified,
                    first: 1,
                    line: 1,
                },
                "again",
            )
            .unwrap();

        let target =
            FindingTarget::line(&comparison(), &FileId::new("src/a.txt"), Side::Modified, 3)
                .unwrap();
        let mut other = self::draft();
        let id = other.add("kept", context(), target).unwrap();
        other
            .keep_unsaved(ComposerPlace::Finding(id.clone()), "a new wording")
            .unwrap();
        other.remove(&id);
        assert_eq!(other.unsaved_places().count(), 0);
    }

    #[test]
    fn a_run_is_undone_once_and_only_recent_runs_keep_their_details() {
        let mut draft = draft();
        let record = |number: u64| RunRecord {
            number,
            plugin: "p".into(),
            title: "P".into(),
            analyzer: "a".into(),
            started: 1,
            finished: 2,
            comparison: ComparisonId::new("c"),
            base_revision: "b".into(),
            head_revision: "h".into(),
            outcome: crate::RunOutcome::Applied,
            findings_added: 0,
            findings_kept: 0,
            findings_refused: 0,
            marks_recorded: 0,
            marks_present: 0,
            marks_refused_off: 0,
            notes: Vec::new(),
            findings_updated: 0,
            findings_withdrawn: 0,
            findings_left: 0,
            marks_held: 0,
            effects: Some(Vec::new()),
            effects_omitted: 0,
            undone: None,
        };
        for number in 1..=(MAX_DETAILED_RUNS as u64 + 2) {
            draft.record_run(record(number));
        }
        assert!(draft.run(1).unwrap().effects.is_none(), "details dropped");
        assert!(draft.run(2).unwrap().effects.is_none());
        assert!(draft.run(3).unwrap().effects.is_some());
        let undone = RunUndone {
            at: 5,
            done: vec!["x".into()],
            kept: Vec::new(),
            not_done: Vec::new(),
        };
        assert!(draft.mark_run_undone(3, undone.clone()));
        assert!(!draft.mark_run_undone(3, undone.clone()), "once only");
        assert!(!draft.mark_run_undone(999, undone));
    }
}
