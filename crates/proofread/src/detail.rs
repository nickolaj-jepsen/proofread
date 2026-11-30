//! The review detail region: one comparison's changes in GPUI Kit's Diff.
//!
//! The detail owns its retained [`DiffState`] outside render, selects a
//! comparison tool through [`proofread_review::ComparisonTools`], and keeps
//! file and change navigation in review identity terms: a file index within
//! the comparison and a changed group within that file. The Diff component
//! owns the viewport and its scrolling; this region asks it to reveal a file
//! header or a changed source line.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::Button,
    button::ButtonVariants as _, diff::Diff, diff::DiffAnnotation, diff::DiffEvent, diff::DiffFile,
    diff::DiffGutterMarker, diff::DiffLinePosition, diff::DiffLineRange, diff::DiffSide,
    diff::DiffState, scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    canvas, div, prelude::FluentBuilder as _, px, rems,
};
use proofread_extensions::ExtensionHost;
use proofread_review::{
    ChangeIdentity, Comparison, ComparisonId, ComparisonTools, CoverageMode, FileId, Finding,
    FindingId, Placement, ReviewKey, Shown, Side, ThreadId,
};

use crate::coverage::{CoverageView, FileMark};
use crate::discussion::{self, ShownThread, ThreadHandler};
use crate::files::FileEntry;
use crate::findings::{self, FindingHandler, PRIVATE_NOTE};
use crate::presentation::{ComparisonPresentation, ShownFile, UnsupportedFile};
use crate::{GoToFile, MarkReviewedAndNext, UnmarkReviewed};
use gpui_kit::Action as _;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;

/// How many comparisons' navigation positions are remembered at once.
///
/// The memory is bounded because one repository can be browsed for thousands
/// of commits: past this many, the least recently left comparison is forgotten
/// and falls back to its first file and change.
const REMEMBERED_COMPARISONS: usize = 64;

/// The keys for reading the diff, said where the diff is. It wraps rather than
/// truncates, and names each key as typed (`p`, not `P`, which reads as Shift).
const DIFF_KEYS: &str = "In the diff: [ previous file · ] next file · p previous change · n next change · \
     Enter reads · Esc list · Up/Down PgUp/PgDn Home/End scroll · Ctrl+G go to a file";

/// The keys for coverage, named only while coverage is collected: with it off
/// the keys do nothing and are not advertised.
pub(crate) const COVERAGE_KEYS: &str =
    " · r mark reviewed and go to the next file · u unmark · Ctrl+Alt+M coverage on or off";

/// One line the reviewer picked in the diff, by where it is rather than by a
/// row: the file's displayed path, the side and the one-based line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinePick {
    pub(crate) path: String,
    pub(crate) side: Side,
    pub(crate) line: usize,
}

/// The lines the reviewer has selected in the diff: a run on one file, from
/// its first line to its last (the line a finding would be written on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineSpan {
    pub(crate) path: String,
    pub(crate) first: usize,
    pub(crate) last: usize,
    /// The line a finding written now goes on.
    pub(crate) target: usize,
}

/// What the detail region asks the workspace to do about private findings.
///
/// The region draws the controls and the findings it is given; the draft
/// itself belongs to the workspace, which answers these requests.
#[derive(Clone, Debug)]
pub(crate) enum DetailEvent {
    /// Write a finding on the selected line (`None`) or on a given one.
    WriteOnLine(Option<LinePick>),
    /// Write a finding on the selected file.
    WriteOnFile,
    /// Write a finding on the whole comparison.
    WriteOnComparison,
    /// Change the words of an existing finding.
    Edit(FindingId),
    /// Remove an existing finding.
    Remove(FindingId),
    /// The reviewer pressed a plugin's finding action on a finding: the action's
    /// key, then the finding.
    RunAction(FindingId, String),
    /// Place an unmatched finding on the line selected in the diff.
    PlaceUnmatched(FindingId),
    /// Keep an unmatched finding as it is.
    KeepUnmatched(FindingId),
    /// Start or continue a reply in a GitHub thread. It is not a finding.
    ReplyTo(ThreadId),
    /// The reviewer chose a GitHub thread, which the thread commands act on.
    SelectThread(ThreadId),
    /// The lines selected in the diff changed, or were cleared.
    LinesSelected(Option<LineSpan>),
    /// The reviewer settled a reply whose send was never confirmed.
    SettleReply(ThreadId, discussion::ReplySettle),
    /// The reviewer chose how coverage is collected.
    SetCoverageMode(CoverageMode),
    /// The reviewer allows analyzers to mark this file again.
    AllowAnalyzers(FileId),
    /// The reviewer moved off a file in Automatic coverage after the end of its
    /// displayed diff had been on screen while it was the file on show.
    LeftAfterItsEnd {
        /// The review whose coverage the file belongs to.
        review: ReviewKey,
        file: FileId,
        /// The change that was displayed.
        change: ChangeIdentity,
    },
}

/// Why the visit to a file may have ended.
#[derive(Clone, Copy)]
enum Leaving<'a> {
    /// Another file was selected, or the comparison was shown again.
    Selection,
    /// This comparison is being replaced by (or prepared again as) the one named.
    Replaced(&'a ComparisonId),
    /// The reviewer left the review altogether.
    Cleared,
    /// What was to be shown could not be: nothing was navigated.
    Failed,
}

/// What Automatic coverage has seen of the one file the reviewer is on.
///
/// It exists only for what was actually painted: a file the reviewer passed
/// over before a frame drew it has none, so mere selection cannot mark it.
#[derive(Clone, Debug)]
struct Visit {
    review: ReviewKey,
    comparison: ComparisonId,
    file: FileId,
    /// The change of the file that was displayed.
    change: ChangeIdentity,
    /// The end of the file's displayed diff was inside the diff's viewport in
    /// a painted frame of this visit.
    end_shown: bool,
    /// The reviewer unmarked the file during this visit, so leaving it does not
    /// mark it again.
    unmarked: bool,
}

/// The comparison currently displayed, with its selected file and change.
#[derive(Clone, Debug)]
struct ShownComparison {
    files: Vec<ShownFile>,
    /// What kind of change each file is, in the same order as `files`.
    entries: Vec<FileEntry>,
    selected_file: usize,
    selected_change: usize,
}

/// How much a comparison changed: its files and its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChangeTotals {
    pub(crate) files: usize,
    pub(crate) added: usize,
    pub(crate) removed: usize,
}

impl ChangeTotals {
    /// The totals as a sentence, for the bar's accessible name.
    pub(crate) fn sentence(self) -> String {
        let plural = |count: usize, one: &str, many: &str| {
            format!("{count} {}", if count == 1 { one } else { many })
        };
        format!(
            "{} changed, {} added, {} removed",
            plural(self.files, "file", "files"),
            plural(self.added, "line", "lines"),
            plural(self.removed, "line", "lines"),
        )
    }
}

/// One comparison's navigated position: which file, and which change in it.
///
/// The file is kept both by its stable identity and by the path the
/// presentation displays, because the two answer different questions. Within
/// one comparison the identity is exact; across comparisons — the comparison
/// of the same commit against another parent, or the same file in another
/// commit — a rename changes the identity by definition, and the path is what
/// still names the file the reviewer was reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailPosition {
    file: Option<FileId>,
    path: Option<String>,
    change: usize,
}

impl DetailPosition {
    /// A position saved by an earlier run: the file by identity and by the path
    /// it showed, and the ordinal of the change in it.
    pub(crate) fn restored(file: Option<FileId>, path: Option<String>, change: usize) -> Self {
        Self { file, path, change }
    }

    /// The file's stable identity, when a file is selected.
    pub(crate) fn file(&self) -> Option<&FileId> {
        self.file.as_ref()
    }

    /// The path the selected file displays.
    pub(crate) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// The ordinal of the current change within the file.
    pub(crate) fn change(&self) -> usize {
        self.change
    }

    /// The position of one comparison's first change of the file at `path`.
    pub fn at_path(path: impl Into<String>) -> Self {
        Self {
            file: None,
            path: Some(path.into()),
            change: 0,
        }
    }
}

/// A destination chosen for one selection, before its comparison is presented.
///
/// It is a one-shot intent: the presentation consumes it, and a comparison
/// started after one already claimed it discards it. Without that claim, an
/// intent chosen for a selection the reviewer abandoned (another commit was
/// chosen while the followed read was still running) would hijack the next
/// presentation.
#[derive(Clone, Debug)]
struct Landing {
    position: DetailPosition,
    /// Whether a comparison start has already claimed this intent.
    claimed: bool,
}

/// The bounded, recency-ordered memory of where each comparison was left.
///
/// Keyed by the comparison's own stable identity, so a commit compared against
/// each of its parents is several entries: those are several comparisons, and
/// each remembers the file and change the reviewer was reading in it.
#[derive(Default)]
struct PositionMemory {
    /// Least recently left first; the last entry is the most recent.
    entries: Vec<(ComparisonId, DetailPosition)>,
}

impl PositionMemory {
    fn remember(&mut self, comparison: &ComparisonId, position: DetailPosition) {
        if let Some(index) = self.entries.iter().position(|(held, _)| held == comparison) {
            self.entries.remove(index);
        }
        self.entries.push((comparison.clone(), position));
        let excess = self.entries.len().saturating_sub(REMEMBERED_COMPARISONS);
        self.entries.drain(..excess);
    }

    fn recall(&self, comparison: &ComparisonId) -> Option<&DetailPosition> {
        self.entries
            .iter()
            .rev()
            .find(|(held, _)| held == comparison)
            .map(|(_, position)| position)
    }

    fn forget_all(&mut self) {
        self.entries.clear();
    }
}

/// The compact navigation state rendered in the detail's caption band.
#[derive(Clone, Debug)]
struct NavState {
    file: usize,
    file_count: usize,
    change: usize,
    change_count: usize,
}

/// The comparison detail region.
pub struct ReviewDetail {
    /// The retained Diff component state; it owns the scrolling. It holds
    /// every file of the comparison, or only the selected file's when the
    /// workspace's file list is the navigator (see [`DiffHolds`]).
    diff: Entity<DiffState>,
    /// Every parsed diff document of the comparison on screen, kept so that a
    /// selection can hand the Diff its file without reading the comparison again.
    documents: Vec<DiffFile>,
    /// Which of the documents the retained Diff currently holds.
    diff_holds: DiffHolds,
    /// The tools a comparison is presented through, shared with the background
    /// executor so a repository comparison is never prepared on the UI thread.
    tools: Arc<ComparisonTools>,
    /// The plugin lifecycle and comparison bridge. The detail owns which
    /// presentation is selected; the host owns the contribution inventory,
    /// the request, and the result.
    extensions: Entity<ExtensionHost>,
    _extensions_subscription: Subscription,
    /// The comparison currently displayed, retained so file navigation can
    /// tell the host which explicitly selected artifact it is comparing.
    comparison: Option<Comparison>,
    /// The file the host has already been told about; navigating within one
    /// file must not start a new plugin request.
    observed_file: Option<FileId>,
    unsupported: Vec<UnsupportedFile>,
    shown: Option<ShownComparison>,
    /// Where each comparison was last left, most recently left last, bounded.
    positions: PositionMemory,
    /// Where the next presented comparison must land, instead of the position
    /// remembered for it.
    ///
    /// It is a one-shot intent for a caller that selects a comparison for a
    /// specific destination (following one file to another commit); the
    /// presentation consumes it, while starting another comparison, a failed
    /// preparation, and leaving the review discard it, so it can never redirect
    /// an unrelated comparison.
    landing: Option<Landing>,
    /// The comparison whose presentation is being prepared off the UI thread.
    pending: Option<ComparisonId>,
    error: Option<String>,
    /// The private findings of the open draft, or `None` when no review draft
    /// is open (a commit, the sample) and findings are not offered.
    findings: Option<Vec<Finding>>,
    /// What the publication history says about each of those findings.
    marks: findings::Marks,
    /// The actions loaded plugins offer on a finding, for its card.
    actions: std::rc::Rc<Vec<findings::ActionOffer>>,
    /// The GitHub threads of the review on screen, placed on this comparison,
    /// or `None` when the review has no thread discussion to show.
    threads: Option<Vec<ShownThread>>,
    /// The focus handle of each thread card in the diff, with the subscription
    /// that brings the card into view when the keyboard moves into it.
    card_focus: std::collections::HashMap<String, (gpui_kit::FocusHandle, Subscription)>,
    /// The title of the provider those threads come from.
    thread_provider: String,
    /// The line the reviewer last chose in the diff.
    ///
    /// Pressing a button elsewhere clears the diff's own selection, so a
    /// pointer user who chose a line and then reached for a command would
    /// otherwise lose it. It is dropped with the comparison and with the file.
    picked: Option<LinePick>,
    /// Whether the last change step crossed into another file, and which way.
    ///
    /// Stepping past a file's last change moves to the next file; the caption
    /// says so until the reviewer moves again, so the step is never a surprise.
    crossed: Option<Crossing>,
    /// Whether the keys are shown in a window too narrow to keep them there.
    keys_open: bool,
    /// The reviewer's coverage of the comparison, or `None` where there is no
    /// review to cover.
    coverage: Option<CoverageView>,
    /// What Automatic coverage has seen of the file on show.
    visit: Option<Visit>,
    /// Whether the workspace's file list or file picker already tells which
    /// files have no text diff, so no comparison-wide band need.
    files_listed: bool,
    /// The paths whose change differs from before the last update.
    updated_paths: std::collections::BTreeSet<String>,
    /// The files a file filter keeps listed, with the comparison it was
    /// computed for, or `None` while every file is listed. It narrows the
    /// list and the stepping between files; nothing else (coverage, findings
    /// and the review's totals are about every file).
    listed: Option<(ComparisonId, std::collections::BTreeSet<FileId>)>,
    _diff_subscription: Subscription,
}

/// What the retained Diff holds of the comparison.
///
/// Where the changed-file list or the file picker is the navigator, the diff
/// pane is one file's: the Diff is handed that file's document alone, so no
/// other file's heading or lines are drawn, scrolled to or in the pane's
/// accessibility tree. Elsewhere (a commit, the sample, a source that lists
/// reviews) it holds the whole comparison as one stacked stream.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffHolds {
    Everything,
    /// The document of the file displayed at this path; `None` when the
    /// selected file has no document to show (its own notice stands there).
    File(Option<String>),
}

/// Which way a change step left its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Crossing {
    Next,
    Previous,
    /// The step found no change after the review's last one.
    PastLast,
    /// The step found no change before the review's first one.
    BeforeFirst,
}

impl EventEmitter<DetailEvent> for ReviewDetail {}

impl ReviewDetail {
    /// Creates the detail region with an empty, split-mode Diff.
    ///
    /// The extension host is composed in rather than owned: this region asks
    /// it which plugin tools exist and records the user's selection, while the
    /// host keeps the plugin lifecycle and the comparison request.
    pub fn new(
        extensions: Entity<ExtensionHost>,
        tools: Arc<ComparisonTools>,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff = cx.new(|cx| {
            DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_mode(gpui_kit::component::diff::DiffMode::Split)
        });
        let subscription = cx.observe(&extensions, |_, _, cx| cx.notify());
        let diff_subscription = cx.subscribe(&diff, |this, _, event: &DiffEvent, cx| match event {
            DiffEvent::SelectionEnded(range) => {
                this.picked = Some(LinePick {
                    path: range.path().to_string(),
                    side: side_of(range.end_side()),
                    line: range.end(),
                });
            }
            DiffEvent::SelectionChanged(range) => {
                let span = range.as_ref().map(|range| LineSpan {
                    path: range.path().to_string(),
                    first: range.start().min(range.end()),
                    last: range.start().max(range.end()),
                    target: range.end(),
                });
                cx.emit(DetailEvent::LinesSelected(span));
            }
            _ => {}
        });
        Self {
            diff,
            documents: Vec::new(),
            diff_holds: DiffHolds::Everything,
            tools,
            extensions,
            _extensions_subscription: subscription,
            comparison: None,
            observed_file: None,
            unsupported: Vec::new(),
            shown: None,
            positions: PositionMemory::default(),
            landing: None,
            pending: None,
            error: None,
            findings: None,
            marks: findings::Marks::default(),
            threads: None,
            card_focus: std::collections::HashMap::new(),
            thread_provider: String::new(),
            picked: None,
            crossed: None,
            keys_open: false,
            coverage: None,
            visit: None,
            files_listed: false,
            updated_paths: Default::default(),
            listed: None,
            actions: Default::default(),
            _diff_subscription: diff_subscription,
        }
    }

    /// Whether the region has something to say before a comparison is shown:
    /// a comparison being prepared, or one that could not be prepared.
    ///
    /// The window asks this so a failure or a wait is stated where the
    /// comparison would be, instead of hiding behind the region's empty state.
    pub(crate) fn has_status(&self) -> bool {
        self.pending.is_some() || self.error.is_some()
    }

    /// Whether a comparison is being prepared and none is shown yet.
    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the selected comparison could not be prepared.
    pub(crate) fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    /// Show the findings of the open draft, or none when no draft is open.
    pub(crate) fn set_findings(&mut self, findings: Option<Vec<Finding>>, cx: &mut Context<Self>) {
        if self.findings != findings {
            self.findings = findings;
            cx.notify();
        }
    }

    /// Show what the history says about each finding.
    /// Offer these plugin actions on every finding's card.
    pub(crate) fn set_finding_actions(
        &mut self,
        offers: Vec<findings::ActionOffer>,
        cx: &mut Context<Self>,
    ) {
        if *self.actions != offers {
            self.actions = std::rc::Rc::new(offers);
            cx.notify();
        }
    }

    pub(crate) fn set_marks(&mut self, marks: findings::Marks, cx: &mut Context<Self>) {
        if self.marks != marks {
            self.marks = marks;
            cx.notify();
        }
    }

    /// Show the GitHub threads of the review, or none where it has no thread
    /// discussion.
    pub(crate) fn set_threads(
        &mut self,
        threads: Option<Vec<ShownThread>>,
        provider: String,
        cx: &mut Context<Self>,
    ) {
        if self.threads != threads || self.thread_provider != provider {
            self.threads = threads;
            self.thread_provider = provider;
            cx.notify();
        }
    }

    /// The title of the provider the shown threads come from.
    pub(crate) fn thread_provider(&self) -> &str {
        &self.thread_provider
    }

    /// How many forge threads are shown on the file at `path`, for its row.
    pub(crate) fn thread_count(&self, path: &str) -> usize {
        self.threads.as_deref().map_or(0, |threads| {
            threads
                .iter()
                .filter(|shown| shown.shown_path() == Some(path))
                .count()
        })
    }

    /// Show a thread where it belongs: its file, and its line when it has one.
    /// A thread that is not on this comparison has no place to go to.
    pub(crate) fn reveal_thread(&mut self, placement: &Placement, cx: &mut Context<Self>) -> bool {
        let (path, line) = match placement {
            Placement::Line { path, side, line } => (path, Some((*side, *line))),
            Placement::File { path } => (path, None),
            Placement::Outdated => return false,
        };
        let Some(file) = self.file_at_path(path) else {
            return false;
        };
        if !self.select_file(&file, cx) {
            return false;
        }
        if let Some((side, line)) = line {
            let position = DiffLinePosition::new(path.clone(), diff_side(side), line);
            self.diff
                .update(cx, |state, cx| state.scroll_to_line(position, cx));
        }
        true
    }

    /// Scroll the diff so the card of thread `id` is where it can be read.
    fn bring_thread_into_view(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        let Some(Placement::Line { path, side, line }) = self
            .threads
            .iter()
            .flatten()
            .find(|shown| shown.thread.id() == id)
            .map(|shown| shown.placement.clone())
        else {
            return;
        };
        let position = DiffLinePosition::new(path, diff_side(side), line);
        self.diff
            .update(cx, |state, cx| state.scroll_to_line(position, cx));
    }

    /// Show the reviewer's coverage, or none where there is no review to cover.
    pub(crate) fn set_coverage(&mut self, coverage: Option<CoverageView>, cx: &mut Context<Self>) {
        if self.coverage != coverage {
            // What was seen under another mode is not evidence for this one:
            // Manual and Off keep no record of the end, and Automatic starts
            // from what is on screen now.
            if self.coverage.as_ref().map(|view| view.mode) != coverage.as_ref().map(|v| v.mode) {
                self.visit = None;
            }
            self.coverage = coverage;
            cx.notify();
        }
    }

    fn collecting_automatically(&self) -> bool {
        self.coverage
            .as_ref()
            .is_some_and(|view| view.mode == CoverageMode::Automatic)
    }

    /// A visit to the selected file: what is needed to mark it later, or `None`
    /// where there is no review or no change to mark.
    fn visit_of_selected(&self, end_shown: bool, unmarked: bool) -> Option<Visit> {
        let review = self.coverage.as_ref()?.review.clone()?;
        let comparison = self.comparison.as_ref()?;
        let file = self.selected_file_id()?;
        let change = comparison
            .files()
            .iter()
            .find(|changed| changed.id() == &file)
            .map(ChangeIdentity::of)?;
        Some(Visit {
            review,
            comparison: comparison.id().clone(),
            file,
            change,
            end_shown,
            unmarked,
        })
    }

    /// The end of the displayed diff of the file at `path` was painted, and was
    /// or was not inside the diff's viewport. Seeing it once is enough: having
    /// seen the end, scrolling back up does not take it back.
    fn end_painted(&mut self, path: &str, visible: bool, cx: &mut Context<Self>) {
        if !visible
            || !self.collecting_automatically()
            || self.selected_file_path().as_deref() != Some(path)
        {
            return;
        }
        let selected = self.selected_file_id();
        if self.visit.as_ref().map(|visit| &visit.file) != selected.as_ref() {
            self.visit = self.visit_of_selected(false, false);
        }
        if let Some(visit) = &mut self.visit
            && !visit.end_shown
            && !visit.unmarked
        {
            visit.end_shown = true;
            cx.notify();
        }
    }

    /// A review update is about to replace the comparison on screen with `next`.
    ///
    /// An update is not the reviewer leaving a file, so it marks nothing. A visit
    /// to a file whose change is exactly the same in `next` goes on, carrying
    /// what was seen of its end; a visit to a file whose change differs, or that
    /// `next` no longer has, ends here, because the end that was painted was the
    /// end of a different change.
    pub(crate) fn carry_visit_into(&mut self, next: &Comparison) {
        let Some(visit) = self.visit.as_mut() else {
            return;
        };
        let same = next
            .file(&visit.file)
            .is_some_and(|file| ChangeIdentity::of(file) == visit.change);
        if same {
            visit.comparison = next.id().clone();
        } else {
            self.visit = None;
        }
    }

    /// The reviewer unmarked the selected file: leaving it does not mark it
    /// again, and what was seen of its end is not counted again this visit.
    pub(crate) fn note_unmarked(&mut self, cx: &mut Context<Self>) {
        self.visit = self.visit_of_selected(false, true);
        cx.notify();
    }

    /// End the visit if the reviewer is no longer on its file; say so when its
    /// end had been shown.
    ///
    /// A visit survives the comparison being shown again as the same one (a
    /// re-read, a restored position) while the file and its change are the
    /// ones that were on screen; a changed change is not what was seen, so it
    /// ends without a mark, and so does a file the comparison no longer has.
    fn settle_visit(&mut self, why: Leaving<'_>, cx: &mut Context<Self>) {
        let Some(visit) = self.visit.as_ref() else {
            return;
        };
        let held = self.comparison.as_ref();
        let same_comparison = match why {
            Leaving::Selection => held.is_some_and(|held| held.id() == &visit.comparison),
            Leaving::Replaced(next) => next == &visit.comparison,
            Leaving::Cleared | Leaving::Failed => false,
        };
        if matches!(why, Leaving::Failed) {
            self.visit = None;
            return;
        }
        if same_comparison {
            let current = held.and_then(|held| held.files().iter().find(|f| f.id() == &visit.file));
            let on_it = self.shown.is_some()
                && self.selected_file_id().as_ref() == Some(&visit.file)
                && current.is_some();
            let preparing = self.shown.is_none() && matches!(why, Leaving::Replaced(_));
            if on_it || preparing {
                // Still the same file of the same comparison, or it is being
                // prepared again: nothing was left.
                if on_it && current.map(ChangeIdentity::of).as_ref() != Some(&visit.change) {
                    self.visit = None;
                }
                return;
            }
            if current.is_none() && self.shown.is_some() {
                // The comparison no longer has the file: it was not left by
                // the reviewer.
                self.visit = None;
                return;
            }
        }
        if let Some(visit) = self.visit.take()
            && visit.end_shown
            && !visit.unmarked
        {
            cx.emit(DetailEvent::LeftAfterItsEnd {
                review: visit.review,
                file: visit.file,
                change: visit.change,
            });
        }
    }

    /// One file's coverage state, for its row; `None` while coverage is off.
    pub(crate) fn file_mark(&self, file: &FileId) -> Option<&FileMark> {
        self.coverage.as_ref()?.marks.get(file)
    }

    /// The total over the files, while coverage is shown.
    pub(crate) fn coverage_progress(&self) -> Option<&crate::coverage::Progress> {
        let view = self.coverage.as_ref().filter(|view| view.mode.is_shown())?;
        view.progress.as_ref()
    }

    /// The sent and not-yet-sent findings of one file, for its row.
    pub(crate) fn finding_ids_in_file(&self, file: &FileId) -> Vec<proofread_review::FindingId> {
        self.findings
            .as_deref()
            .map_or_else(Vec::new, |findings| findings::ids_in_file(findings, file))
    }

    /// Whether the commands that mark and unmark are on offer.
    pub(crate) fn offers_coverage(&self) -> bool {
        self.coverage
            .as_ref()
            .is_some_and(CoverageView::offers_marks)
    }

    /// Mark the files whose change differs from before the last update.
    pub(crate) fn set_updated_paths(
        &mut self,
        paths: std::collections::BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        if self.updated_paths != paths {
            self.updated_paths = paths;
            cx.notify();
        }
    }

    /// Whether the file at `path` changed in the update just made.
    pub(crate) fn changed_in_update(&self, path: &str) -> bool {
        self.updated_paths.contains(path)
    }

    /// How many private findings are about one file, for its row.
    pub(crate) fn finding_count(&self, file: &FileId) -> usize {
        self.findings
            .as_deref()
            .map_or(0, |findings| findings::count_in_file(findings, file))
    }

    /// The comparison on screen.
    pub(crate) fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    /// The identity of the selected file.
    pub(crate) fn selected_file_id(&self) -> Option<FileId> {
        let shown = self.shown.as_ref()?;
        shown
            .files
            .get(shown.selected_file)
            .map(|file| file.file.clone())
    }

    /// The file whose diff displays `path`.
    pub(crate) fn file_at_path(&self, path: &str) -> Option<FileId> {
        self.shown
            .as_ref()?
            .files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.file.clone())
    }

    /// Say whether the workspace lists the changed files itself (the file list
    /// or the file picker is the navigator). Then each file's own row says it
    /// has no text diff, and no comparison-wide band repeats that above the
    /// selected file's diff. Takes effect on the next frame; it is the
    /// workspace's own observation, so it does not ask for one.
    pub(crate) fn set_files_listed(&mut self, listed: bool) {
        self.files_listed = listed;
    }

    /// Show or hide the keys for reading, in a window too narrow to keep them
    /// on screen.
    pub(crate) fn toggle_keys(&mut self, cx: &mut Context<Self>) {
        self.keys_open = !self.keys_open;
        cx.notify();
    }

    /// Put the keyboard in the diff itself, where lines are selected.
    pub(crate) fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.diff.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

    /// Select the first line of the change the reviewer is on and put the
    /// keyboard in the diff, so Shift+Up and Shift+Down move from there.
    ///
    /// This is how a keyboard-only reviewer reaches a line: `p` and `n` choose
    /// the change, this command selects its first line, and the diff's own keys
    /// move the selection. A file with no changed text line has none to select.
    pub(crate) fn select_current_line(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<LinePick> {
        let shown = self.shown.as_ref()?;
        let file = shown.files.get(shown.selected_file)?;
        let change = file.changes.get(shown.selected_change)?;
        let (side, line) = if !change.modified().is_empty() {
            (Side::Modified, change.modified().start())
        } else if !change.original().is_empty() {
            (Side::Original, change.original().start())
        } else {
            return None;
        };
        let pick = LinePick {
            path: file.path.clone(),
            side,
            line,
        };
        let range = DiffLineRange::new(pick.path.clone(), diff_side(side), line, line);
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        self.focus_diff(window, cx);
        Some(pick)
    }

    /// The line the reviewer selected in the diff, when one is.
    ///
    /// A selection is one line or a run of them. A finding is anchored to the
    /// last line of the run: the diff reports a run as its first and last
    /// lines, and the last is where a selection grown downwards ends.
    pub(crate) fn selected_line(&self, cx: &App) -> Option<LinePick> {
        // A selection belongs to the file it was made in: one that is left
        // behind by moving to another file is no selection here.
        let on_screen = self.shown.as_ref().and_then(|shown| {
            shown
                .files
                .get(shown.selected_file)
                .map(|file| file.path.as_str())
        });
        match self.diff.read(cx).selected_lines() {
            Some(range) if on_screen == Some(range.path().as_ref()) => Some(LinePick {
                path: range.path().to_string(),
                side: side_of(range.end_side()),
                line: range.end(),
            }),
            Some(_) => None,
            None => self.picked.clone(),
        }
    }

    /// Forget the lines selected in the diff, with the pointer's own memory of
    /// them: a selection does not outlive the file or change it was made in.
    fn clear_line_selection(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
        cx.emit(DetailEvent::LinesSelected(None));
    }

    /// Show a finding where it belongs: its file, and its line when it has one.
    ///
    /// Returns whether the finding's file is part of the comparison on screen.
    pub(crate) fn reveal_finding(&mut self, finding: &Finding, cx: &mut Context<Self>) -> bool {
        let Some(file) = finding.shown_file() else {
            // A comparison finding is everywhere; a finding whose file left the
            // review is nowhere on screen.
            return !finding.is_unmatched();
        };
        if !self.select_file(file.file(), cx) {
            return false;
        }
        if let Shown::Line(file, line) = finding.shown() {
            let position =
                DiffLinePosition::new(file.path().to_owned(), diff_side(line.side()), line.line());
            self.diff
                .update(cx, |state, cx| state.scroll_to_line(position, cx));
        }
        true
    }

    /// Whether a comparison is currently displayed.
    ///
    /// The comparison-tool choice belongs to a shown comparison; before one is
    /// selected there is no object for the choice to act on.
    pub fn has_comparison(&self) -> bool {
        self.shown.is_some()
    }

    /// Display a comparison's changes, selecting its first file and change.
    ///
    /// The tool is chosen through the comparison contract; a comparison no
    /// registered tool supports, or a patch the Diff component cannot parse,
    /// is reported instead of showing stale changes.
    pub fn show(&mut self, comparison: &Comparison, cx: &mut Context<Self>) {
        // The same identities with different content are a different
        // comparison: a source may answer again for the same comparison id
        // (a plugin's fixture data changed, for instance), and the detail must
        // show what the source now supplies rather than the earlier copy.
        if self.comparison.as_ref() == Some(comparison) {
            return;
        }
        self.pending = None;
        self.reset(Leaving::Replaced(comparison.id()), cx);
        // Ownership starts at the comparison boundary: any request or result
        // that belonged to the replaced comparison is invalidated before the
        // fallible presentation work below, so a failure or an empty
        // comparison cannot leave plugin work alive under new detail state.
        self.extensions
            .update(cx, |host, cx| host.observe_comparison(comparison, None, cx));

        match ComparisonPresentation::prepare(comparison, &self.tools) {
            Ok(presentation) => self.present(comparison, presentation, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    /// Show that a comparison is being prepared, and invalidate what came before.
    ///
    /// A repository comparison is read and diffed on the background executor.
    /// The previous comparison, its navigation, and the plugin work that
    /// belonged to it are discarded *before* that fallible work starts, so a
    /// late failure or an empty result cannot leave an older presentation live.
    ///
    /// A landing intent belongs to one selection. The first comparison started
    /// after the intent claims it; a second start finds it already claimed and
    /// discards it, because it was chosen for the selection that was abandoned.
    pub(crate) fn begin_comparison(&mut self, comparison: &ComparisonId, cx: &mut Context<Self>) {
        claim_landing(&mut self.landing);
        self.reset(Leaving::Replaced(comparison), cx);
        self.pending = Some(comparison.clone());
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        cx.notify();
    }

    /// Show a comparison already prepared off the UI thread.
    ///
    /// The caller has already checked that this result belongs to the
    /// comparison the workspace currently shows; the detail still takes
    /// ownership of the comparison from the boundary inwards.
    pub(crate) fn show_prepared(
        &mut self,
        comparison: &Comparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        let was_pending = self.pending.take().is_some();
        // The same comparison with the same content is already on screen. A
        // repeated answer for it — a read that found nothing new, or a caller
        // that asked again — must not reset the reviewer's file and change, and
        // must not invalidate plugin work that still describes what is shown.
        if self.landing.is_none() && self.comparison.as_ref() == Some(comparison) {
            if was_pending {
                cx.notify();
            }
            return;
        }
        self.reset(Leaving::Replaced(comparison.id()), cx);
        self.extensions
            .update(cx, |host, cx| host.observe_comparison(comparison, None, cx));
        self.present(comparison, presentation, cx);
    }

    /// Report that the selected comparison could not be prepared.
    pub(crate) fn show_problem(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.pending = None;
        self.reset(Leaving::Failed, cx);
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        self.fail(message, cx);
    }

    /// Drop the displayed comparison while keeping the plugin boundary honest.
    ///
    /// The position the comparison was left on is remembered before it is
    /// cleared: navigating away and back must return the reviewer to the same
    /// file and change, not to the comparison's first one.
    fn reset(&mut self, why: Leaving<'_>, cx: &mut Context<Self>) {
        self.settle_visit(why, cx);
        self.remember_shown();
        self.clear_line_selection(cx);
        self.crossed = None;
        self.shown = None;
        self.comparison = None;
        self.observed_file = None;
        self.unsupported.clear();
        self.error = None;
        self.documents.clear();
        self.diff_holds = DiffHolds::Everything;
        self.diff
            .update(cx, |state, cx| state.set_files(Vec::new(), cx));
    }

    /// Remember where the comparison on screen was left, if one is.
    fn remember_shown(&mut self) {
        let (Some(comparison), Some(position)) = (self.comparison.as_ref(), self.position()) else {
            return;
        };
        self.positions.remember(comparison.id(), position);
    }

    /// Apply a prepared presentation to the detail region.
    ///
    /// The comparison lands where the caller asked it to land, else where it
    /// was last left, else on its first file and change. A remembered file that
    /// no longer exists — and a remembered change beyond the file's current
    /// changes — falls back instead of pointing at whatever now sits there.
    fn present(
        &mut self,
        comparison: &Comparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        self.unsupported = presentation.unsupported().to_vec();
        self.documents = presentation.files();
        self.diff_holds = DiffHolds::Everything;
        self.diff
            .update(cx, |state, cx| state.set_files(presentation.files(), cx));
        self.comparison = Some(comparison.clone());
        if self
            .listed
            .as_ref()
            .is_some_and(|(computed_for, _)| computed_for != comparison.id())
        {
            self.listed = None;
        }
        let shown = presentation.shown();
        let entries = {
            let changed: std::collections::HashMap<&FileId, &proofread_review::ChangedFile> =
                comparison
                    .files()
                    .iter()
                    .map(|file| (file.id(), file))
                    .collect();
            shown
                .iter()
                .map(|file| match changed.get(&file.file) {
                    Some(changed) => FileEntry::of(changed, file.unsupported.is_some()),
                    None => FileEntry::path_only(file.file.clone(), file.path.clone()),
                })
                .collect()
        };
        self.shown = Some(ShownComparison {
            files: shown,
            entries,
            selected_file: 0,
            selected_change: 0,
        });
        // The one-shot landing intent belongs to this presentation and is
        // consumed by it, whether or not it names a file this comparison has.
        let landing = self
            .landing
            .take()
            .map(|landing| landing.position)
            .or_else(|| self.positions.recall(comparison.id()).cloned());
        if let Some(position) = landing {
            self.apply_position(&position);
            self.reveal_selected(cx);
        }
        // The host receives the comparison and the explicitly selected file:
        // it never chooses a different file on its own.
        self.observe_current_file(cx);
        // The same comparison shown again keeps a visit to the file that is
        // still on show; any other presentation ends it.
        self.settle_visit(Leaving::Selection, cx);
        cx.notify();
    }

    /// Select the file and change a position names, clamped to what exists.
    ///
    /// The file is resolved by identity first and by display path second: an
    /// identity that no longer exists is not clamped to the same list position,
    /// because that would silently land on a different file. Returns whether
    /// the position's own file (by identity or path) was found; when it was
    /// not, the comparison's first file is selected instead.
    fn apply_position(&mut self, position: &DetailPosition) -> bool {
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        let Some((index, change, found)) = resolve_position(&shown.files, position) else {
            return false;
        };
        if let Some(shown) = self.shown.as_mut() {
            shown.selected_file = index;
            shown.selected_change = change;
        }
        found
    }

    /// Reveal the selected file, at its selected change when it has one.
    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return;
        };
        if file.changes.get(shown.selected_change).is_some() {
            self.reveal_change(cx);
        } else {
            self.reveal_file(cx);
        }
    }

    /// Leave the current comparison without a replacement.
    ///
    /// Switching review sources discards the comparison they were showing, and
    /// the plugin work that belonged to it: an answer for a comparison the
    /// workspace no longer displays may not stay live. The remembered positions
    /// go with it: they describe comparisons of the review being left, and the
    /// next review may name the same commit (a second clone of one repository,
    /// for instance) without being the same review.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.landing = None;
        self.reset(Leaving::Cleared, cx);
        self.positions.forget_all();
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        cx.notify();
    }

    /// Tell the host which comparison and explicit file the detail is showing.
    fn observe_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        let Some(file) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.get(shown.selected_file))
            .map(|file| file.file.clone())
        else {
            return;
        };
        if self.observed_file.as_ref() == Some(&file) {
            return;
        }
        self.observed_file = Some(file.clone());
        self.extensions.update(cx, |host, cx| {
            host.observe_comparison(&comparison, Some(&file), cx)
        });
    }

    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        // A landing intent that guided the failed comparison must not redirect
        // a later, unrelated one.
        self.landing = None;
        self.reset(Leaving::Failed, cx);
        self.error = Some(message.into());
        cx.notify();
    }

    /// Reveal the next changed group, moving into the next file at its end.
    pub fn show_next_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(1, cx);
    }

    /// Reveal the previous changed group, moving into the previous file at its
    /// start.
    pub fn show_previous_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(-1, cx);
    }

    /// Whether the file at `index` is listed: every file is, unless a file
    /// filter keeps only some.
    fn is_listed(&self, index: usize) -> bool {
        match (&self.listed, &self.shown) {
            (Some((_, keep)), Some(shown)) => shown
                .entries
                .get(index)
                .is_some_and(|entry| keep.contains(entry.id())),
            _ => true,
        }
    }

    /// The nearest listed file after (or before) `from`.
    fn listed_neighbour(&self, from: usize, forward: bool) -> Option<usize> {
        let count = self.shown.as_ref()?.files.len();
        if forward {
            (from + 1..count).find(|index| self.is_listed(*index))
        } else {
            (0..from).rev().find(|index| self.is_listed(*index))
        }
    }

    /// Reveal the next file's first change.
    pub fn show_next_file(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(next) = self.listed_neighbour(shown.selected_file, true) else {
            return;
        };
        if let Some(shown) = self.shown.as_mut() {
            shown.selected_file = next;
            shown.selected_change = 0;
        }
        self.reveal_file(cx);
    }

    /// Reveal one changed file selected by its stable identity.
    ///
    /// Group navigation resolves a file by identity, so a reference to a file
    /// this comparison no longer contains is refused rather than clamped to
    /// whichever file now sits at that position. Returns whether the file is
    /// part of the displayed comparison.
    pub fn select_file(&mut self, file: &FileId, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.shown.as_mut() else {
            return false;
        };
        let Some(index) = shown.files.iter().position(|held| &held.file == file) else {
            return false;
        };
        shown.selected_file = index;
        shown.selected_change = 0;
        self.clear_line_selection(cx);
        self.reveal_file(cx);
        true
    }

    /// The changed files of the displayed comparison, in order, each with the
    /// kind of change it is.
    pub(crate) fn file_entries(&self) -> &[FileEntry] {
        self.shown
            .as_ref()
            .map_or(&[], |shown| shown.entries.as_slice())
    }

    /// List only the files a file filter kept for `comparison`, or every file
    /// again with `None`.
    ///
    /// When the selected file is not kept, the first listed file is selected
    /// instead (by the ordinary file selection, so a coverage mark follows
    /// only from the ordinary rule) and its path is returned so the move can be
    /// said. Nothing else changes: the draft, coverage and findings do not
    /// depend on what is listed.
    pub(crate) fn set_listed_files(
        &mut self,
        listed: Option<(ComparisonId, std::collections::BTreeSet<FileId>)>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.listed = listed;
        cx.notify();
        let selected = self.shown.as_ref()?.selected_file;
        if self.is_listed(selected) {
            return None;
        }
        let first = (0..self.shown.as_ref()?.files.len()).find(|index| self.is_listed(*index))?;
        let shown = self.shown.as_mut()?;
        shown.selected_file = first;
        shown.selected_change = 0;
        let path = shown.files[first].path.clone();
        self.clear_line_selection(cx);
        self.reveal_file(cx);
        Some(path)
    }

    /// Whether the file filter lists the file: true while none is applied.
    pub(crate) fn lists_file(&self, file: &FileId) -> bool {
        self.listed
            .as_ref()
            .is_none_or(|(_, keep)| keep.contains(file))
    }

    /// The position of the selected file among [`Self::file_entries`].
    pub(crate) fn selected_file_index(&self) -> Option<usize> {
        self.shown.as_ref().map(|shown| shown.selected_file)
    }

    /// The display path of the file the region currently selects.
    /// What the shown comparison changed, or `None` when none is shown.
    pub(crate) fn change_totals(&self) -> Option<ChangeTotals> {
        let shown = self.shown.as_ref()?;
        let (added, removed) = shown
            .files
            .iter()
            .flat_map(|file| file.changes.iter())
            .fold((0, 0), |(added, removed), change| {
                (
                    added + change.modified().len(),
                    removed + change.original().len(),
                )
            });
        Some(ChangeTotals {
            files: shown.files.len(),
            added,
            removed,
        })
    }

    pub fn selected_file_path(&self) -> Option<String> {
        let shown = self.shown.as_ref()?;
        shown
            .files
            .get(shown.selected_file)
            .map(|file| file.path.clone())
    }

    /// Where the region currently is, or `None` when no comparison is shown.
    pub fn position(&self) -> Option<DetailPosition> {
        let shown = self.shown.as_ref()?;
        let file = shown.files.get(shown.selected_file);
        Some(DetailPosition {
            file: file.map(|held| held.file.clone()),
            path: file.map(|held| held.path.clone()),
            change: shown.selected_change,
        })
    }

    /// Land the next presented comparison on `position`, instead of the
    /// position remembered for that comparison.
    ///
    /// This is a one-shot intent for a selection made for a specific
    /// destination — following one file to another commit, or returning to a
    /// captured review position across an off-thread read. It belongs to the
    /// selection it precedes: the next comparison started claims it, the
    /// presentation consumes it, and a comparison started after that claim
    /// discards it. A failed preparation and leaving the review discard it too,
    /// so a destination chosen for an abandoned selection can never redirect an
    /// unrelated one.
    pub fn land_next_on(&mut self, position: DetailPosition) {
        self.landing = Some(Landing {
            position,
            claimed: false,
        });
    }

    /// Whether the region is displaying this exact comparison.
    ///
    /// Selecting the comparison already on screen is not a navigation step: a
    /// caller uses this to answer the same selection without starting another
    /// read, which would reset nothing only if the position were remembered —
    /// better not to leave the comparison at all.
    pub fn shows_comparison(&self, comparison: &ComparisonId) -> bool {
        self.shown.is_some()
            && self
                .comparison
                .as_ref()
                .is_some_and(|held| held.id() == comparison)
    }

    /// Reveal the first file's first change.
    pub fn show_first_file(&mut self, cx: &mut Context<Self>) {
        let first = (0..self.shown.as_ref().map_or(0, |shown| shown.files.len()))
            .find(|index| self.is_listed(*index))
            .unwrap_or(0);
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        shown.selected_file = first;
        shown.selected_change = 0;
        self.reveal_file(cx);
    }

    /// Reveal the last file's first change.
    pub fn show_last_file(&mut self, cx: &mut Context<Self>) {
        let count = self.shown.as_ref().map_or(0, |shown| shown.files.len());
        let last = (0..count)
            .rev()
            .find(|index| self.is_listed(*index))
            .unwrap_or_else(|| count.saturating_sub(1));
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        shown.selected_file = last;
        shown.selected_change = 0;
        self.reveal_file(cx);
    }

    /// Reveal the previous file's first change.
    pub fn show_previous_file(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(previous) = self.listed_neighbour(shown.selected_file, false) else {
            return;
        };
        if let Some(shown) = self.shown.as_mut() {
            shown.selected_file = previous;
            shown.selected_change = 0;
        }
        self.reveal_file(cx);
    }

    fn step_change(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(selected_file) = self.shown.as_ref().map(|shown| shown.selected_file) else {
            return;
        };
        // Crossing into another file stays among the listed files.
        let before = self.listed_neighbour(selected_file, false);
        let after = self.listed_neighbour(selected_file, true);
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return;
        };
        let count = file.changes.len();
        let target = shown.selected_change as isize + delta;
        let mut crossed = None;
        if (0..count as isize).contains(&target) {
            shown.selected_change = target as usize;
        } else if target < 0 {
            let Some(before) = before else {
                self.crossed = Some(Crossing::BeforeFirst);
                cx.notify();
                return;
            };
            shown.selected_file = before;
            let count = shown.files[shown.selected_file].changes.len();
            shown.selected_change = count.saturating_sub(1);
            crossed = Some(Crossing::Previous);
        } else {
            let Some(after) = after else {
                self.crossed = Some(Crossing::PastLast);
                cx.notify();
                return;
            };
            shown.selected_file = after;
            shown.selected_change = 0;
            crossed = Some(Crossing::Next);
        }
        self.crossed = crossed;
        self.clear_line_selection(cx);
        self.reveal_change(cx);
    }

    fn reveal_file(&mut self, cx: &mut Context<Self>) {
        self.settle_visit(Leaving::Selection, cx);
        self.crossed = None;
        // Whatever line was selected was selected in the file being left.
        self.clear_line_selection(cx);
        self.sync_diff(cx);
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        if let Some(file) = shown.files.get(shown.selected_file)
            && file.unsupported.is_none()
        {
            let path = file.path.clone();
            self.diff
                .update(cx, |state, cx| state.scroll_to_file(&path, cx));
        }
        self.observe_current_file(cx);
        cx.notify();
    }

    /// Hand the Diff what the pane must show: the selected file's document
    /// alone where the file list is the navigator, the whole comparison
    /// elsewhere. It changes nothing while the Diff already holds it, so
    /// stepping through one file's changes keeps its scrolling.
    ///
    /// A new document set starts at the top; the change the reviewer is on is
    /// scrolled to again, so a selection never lands somewhere else.
    fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let wanted = if self.files_listed {
            DiffHolds::File(self.selected_document_path())
        } else {
            DiffHolds::Everything
        };
        if wanted == self.diff_holds {
            return;
        }
        let files = match &wanted {
            DiffHolds::Everything => self.documents.clone(),
            DiffHolds::File(Some(path)) => self
                .documents
                .iter()
                .filter(|document| document.path().as_ref() == path.as_str())
                .cloned()
                .collect(),
            DiffHolds::File(None) => Vec::new(),
        };
        self.diff_holds = wanted;
        self.diff.update(cx, |state, cx| state.set_files(files, cx));
        self.scroll_to_change(cx);
    }

    /// The path of the selected file's diff document, when it has one.
    fn selected_document_path(&self) -> Option<String> {
        let shown = self.shown.as_ref()?;
        let file = shown.files.get(shown.selected_file)?;
        if file.unsupported.is_some() {
            return None;
        }
        self.documents
            .iter()
            .any(|document| document.path().as_ref() == file.path.as_str())
            .then(|| file.path.clone())
    }

    fn reveal_change(&mut self, cx: &mut Context<Self>) {
        self.settle_visit(Leaving::Selection, cx);
        self.sync_diff(cx);
        self.scroll_to_change(cx);
        // Moving to another file is an explicit artifact selection too.
        self.observe_current_file(cx);
        cx.notify();
    }

    /// Scroll the Diff to the first line of the selected change.
    fn scroll_to_change(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return;
        };
        // A file with no changed group (an artifact the text presentation
        // cannot show) has nothing to scroll to, but selecting it is still a
        // real navigation step: the caption and the explicit artifact the host
        // carries must follow it.
        if let Some(change) = file.changes.get(shown.selected_change) {
            // A pure insertion has no original line and a pure deletion no
            // modified line; reveal whichever side the group actually touches.
            let position = if !change.modified().is_empty() {
                Some(DiffLinePosition::new(
                    file.path.clone(),
                    DiffSide::Modified,
                    change.modified().start(),
                ))
            } else if !change.original().is_empty() {
                Some(DiffLinePosition::new(
                    file.path.clone(),
                    DiffSide::Original,
                    change.original().start(),
                ))
            } else {
                None
            };
            if let Some(position) = position {
                self.diff
                    .update(cx, |state, cx| state.scroll_to_line(position, cx));
            }
        }
    }

    fn nav_state(&self) -> Option<NavState> {
        let shown = self.shown.as_ref()?;
        let change_count = shown
            .files
            .get(shown.selected_file)
            .map_or(0, |file| file.changes.len());
        Some(NavState {
            file: shown.selected_file + 1,
            file_count: shown.files.len(),
            change: shown.selected_change + 1,
            change_count,
        })
    }

    fn render_nav(&self, nav: NavState, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let has_previous_file = nav.file > 1;
        let has_next_file = nav.file < nav.file_count;
        let has_previous_change = nav.change > 1 || nav.file > 1;
        let has_next_change = nav.change < nav.change_count || nav.file < nav.file_count;
        let file_label = format!("File {} of {}", nav.file, nav.file_count);
        let selected = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.get(shown.selected_file));
        let selected_unsupported = selected.is_some_and(|file| file.unsupported.is_some());
        // A file can change without a changed text line: a pure rename, a
        // mode-only change, or a created empty file. The tool states what
        // changed in one line, and the caption must not claim nothing changed.
        let summary = selected.and_then(|file| file.summary.clone());
        let change_label = if selected_unsupported {
            "Not shown as text".to_owned()
        } else if nav.change_count == 0 {
            summary.clone().unwrap_or_else(|| {
                // Where no mode was declared a mode-only change looks exactly
                // like no change at all, so the caption does not claim it.
                if self.comparison.as_ref().is_some_and(|c| !c.modes_known()) {
                    "No lines changed · file modes not known".to_owned()
                } else {
                    "No lines changed".to_owned()
                }
            })
        } else {
            format!("Change {} of {}", nav.change, nav.change_count)
        };
        // Said beside the count, not in it: where the next or previous change
        // step leaves this file, or has just left another.
        let note = match self.crossed {
            Some(Crossing::Next) => Some("Moved to the next file".to_owned()),
            Some(Crossing::Previous) => Some("Moved to the previous file".to_owned()),
            Some(Crossing::PastLast) => Some("This is the last change of the review".to_owned()),
            Some(Crossing::BeforeFirst) => {
                Some("This is the first change of the review".to_owned())
            }
            None if !selected_unsupported
                && nav.change_count > 0
                && nav.change == nav.change_count
                && nav.file < nav.file_count =>
            {
                Some("Last change here · n opens the next file".to_owned())
            }
            None => None,
        };
        let tooltip_of = |text: String| {
            move |window: &mut Window, cx: &mut App| {
                gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
            }
        };
        let row = div()
            .id("proofread-detail-caption-row")
            .flex_shrink_0()
            .h_9()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .child(
                // The file picker is the way to any file by name, and where the
                // list lives when the window leaves it no column.
                Button::new("proofread-files-open")
                    .xsmall()
                    .ghost()
                    .flex_shrink_0()
                    .label("Files…")
                    .accessibility_label("Go to file")
                    .tooltip("Go to a changed file by name · press Ctrl+G")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(GoToFile.boxed_clone(), cx);
                    }),
            )
            .child(nav_button(
                "proofread-previous-file",
                IconName::ChevronLeft,
                "Previous file",
                "[",
                has_previous_file,
                cx.listener(|this, _, _, cx| this.show_previous_file(cx)),
            ))
            .child(nav_button(
                "proofread-next-file",
                IconName::ChevronRight,
                "Next file",
                "]",
                has_next_file,
                cx.listener(|this, _, _, cx| this.show_next_file(cx)),
            ))
            .child(
                div()
                    .id("proofread-file-indicator")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(file_label.clone())
                    .child(file_label),
            )
            .children(narrow.then(|| {
                Button::new("proofread-keys-toggle")
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .label("Keys")
                    .accessibility_label("Show or hide the keys for reading a review")
                    .selected(self.keys_open)
                    .tooltip("Show or hide the keys for reading a review · press ?")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_keys(cx)))
            }))
            .children(
                (!self.files_listed)
                    .then(|| {
                        selected.map(|file| {
                            Self::render_selected_path(&file.path, "proofread-selected-path", cx)
                        })
                    })
                    .flatten(),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("proofread-change-indicator")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(change_label.clone())
                    .min_w_0()
                    .truncate()
                    .tooltip(tooltip_of(change_label.clone()))
                    .child(change_label),
            )
            .child(nav_button(
                "proofread-previous-change",
                IconName::ChevronUp,
                "Previous change",
                "p",
                has_previous_change,
                cx.listener(|this, _, _, cx| this.show_previous_change(cx)),
            ))
            .child(nav_button(
                "proofread-next-change",
                IconName::ChevronDown,
                "Next change",
                "n",
                has_next_change,
                cx.listener(|this, _, _, cx| this.show_next_change(cx)),
            ));
        div()
            .id("proofread-detail-caption")
            .test_support()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme.border)
            .child(row)
            // What the last step did, on a line of its own that wraps: a status
            // is said in full, never cut to fit beside the controls.
            .children(note.map(|note| {
                div()
                    .id("proofread-change-note")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(note.clone())
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(note)
            }))
    }
}

/// Claim a landing intent for the comparison that is starting.
///
/// The first start after the intent takes it; a later start finds it claimed
/// and discards it, because it was chosen for a selection the reviewer left. A
/// start with no intent is not an error: most selections have no destination.
fn claim_landing(landing: &mut Option<Landing>) {
    match landing.as_mut() {
        Some(intent) if !intent.claimed => intent.claimed = true,
        Some(_) => *landing = None,
        None => {}
    }
}

/// Resolve a position against the files a comparison shows.
///
/// Returns the file index, the change index clamped to that file's changes, and
/// whether the position's own file was found. An identity that is gone is
/// matched by display path next — a rename keeps the path the reviewer was
/// reading — and only then falls back to the first file. A comparison with no
/// file has nothing to select.
fn resolve_position(
    files: &[ShownFile],
    position: &DetailPosition,
) -> Option<(usize, usize, bool)> {
    let by_identity = position
        .file
        .as_ref()
        .and_then(|file| files.iter().position(|held| &held.file == file));
    let by_path = if by_identity.is_some() {
        None
    } else {
        position
            .path
            .as_deref()
            .and_then(|path| files.iter().position(|held| held.path == path))
    };
    let found = by_identity.or(by_path);
    let index = found.or_else(|| (!files.is_empty()).then_some(0))?;
    let changes = files[index].changes.len();
    let change = if changes == 0 {
        0
    } else {
        position.change.min(changes - 1)
    };
    Some((index, change, found.is_some()))
}

/// One compact icon button with an accessible name and tooltip.
fn nav_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    key: &'static str,
    enabled: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    // The tooltip names the key as it is typed: the Kit's own key chip shows a
    // capital letter, which reads as Shift.
    Button::new(id)
        .icon(Icon::new(icon))
        .xsmall()
        .ghost()
        .accessibility_label(label)
        .tooltip(format!("{label} · press {key}"))
        .disabled(!enabled)
        .on_click(on_click)
}

impl Render for ReviewDetail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The workspace says whether the file list is the navigator while it
        // renders, which can be after the comparison was presented.
        if self.shown.is_some() {
            self.sync_diff(cx);
        }
        let theme = cx.theme();
        let mut root = div()
            .id("proofread-detail-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .text_color(theme.foreground);
        if let Some(pending) = &self.pending {
            let _ = pending;
            return root.child(
                div()
                    .id("proofread-comparison-loading")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Preparing this comparison…")
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Preparing this comparison…"),
            );
        }
        if let Some(error) = &self.error {
            return root.child(
                div()
                    .id("proofread-detail-error")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(error.clone())
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(error.clone()),
            );
        }
        let Some(nav) = self.nav_state() else {
            return root;
        };

        // A comparison with no changed files is an answer, not a missing one:
        // say so instead of drawing an empty diff with a file counter.
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.files.is_empty())
        {
            return root.child(
                div()
                    .id("proofread-comparison-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("This comparison has no changed files.")
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("This comparison has no changed files."),
            );
        }
        // Where the window keeps the file list beside the diff, one line of keys
        // is always on screen; where it does not, the keys are one press of `?`
        // away, so they never cost the diff its height.
        let roomy = window.viewport_size().width
            >= crate::FILES_PANE_MIN_VIEWPORT.to_pixels(window.rem_size());
        // What the comparison as a whole could not show is said above the file
        // being read, never between its summary and its diff, where it would
        // read as being about that file.
        if !self.unsupported.is_empty() && !self.files_listed {
            root = root.child(self.render_unsupported(cx));
        }
        root = root.child(self.render_nav(nav, !roomy, cx));
        let mut keys_text = if self.offers_coverage() {
            format!("{DIFF_KEYS}{COVERAGE_KEYS}")
        } else {
            DIFF_KEYS.to_owned()
        };
        if self.threads.is_some() {
            keys_text.push_str(&discussion::thread_keys(&self.thread_provider));
        }
        root = root.children((roomy || self.keys_open).then(|| {
            div()
                .id("proofread-keys-hint")
                .role(Role::Label)
                .test_support()
                .aria_label(keys_text.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(keys_text.clone())
        }));
        if self.findings.is_some() {
            root = root.child(self.render_finding_strip(cx));
        }
        if self.coverage.is_some() {
            root = root.child(self.render_coverage_strip(cx));
        }
        // A change the diff's own header cannot be trusted to make plain — a
        // rename, a mode change, a file with no text — is named above it, so a
        // rename with no edits is never an empty diff and a file with no text
        // diff is never an unchanged one.
        let selected = self
            .selected_entry()
            .filter(|entry| !entry.change().is_plain());
        // Where the list is the navigator the file header is the one place the
        // path is named, with room; elsewhere the caption's row names it.
        root = match selected {
            Some(entry) => root.child(Self::render_file_banner(&entry, self.files_listed, cx)),
            None if self.files_listed => match self.selected_file_path() {
                Some(path) => root.child(Self::render_file_path_row(&path, cx)),
                None => root,
            },
            None => root,
        };
        let file_findings = self.render_file_findings(cx);
        root = root.children(file_findings);
        let file_threads = self.render_file_threads(cx);
        root = root.children(file_threads);
        // The diff stays in the tree, so its scrolling and focus survive; a file
        // with no text diff is covered by its own notice, so no neighbouring
        // file's diff is on screen as though it were this one's.
        let notice = self.selected_no_text_summary();
        let no_text =
            notice.map(|summary| self.render_no_text_notice(summary, cx).into_any_element());
        let background = cx.theme().background;
        root.child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_diff(cx))
                .children(no_text.map(|notice| {
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(background)
                        .child(notice)
                })),
        )
    }
}

fn edit_handler(detail: &Entity<ReviewDetail>) -> FindingHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let id = id.clone();
        detail.update(cx, |_, cx| cx.emit(DetailEvent::Edit(id)));
    })
}

fn remove_handler(detail: &Entity<ReviewDetail>) -> FindingHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let id = id.clone();
        detail.update(cx, |_, cx| cx.emit(DetailEvent::Remove(id)));
    })
}

fn card_handlers(
    detail: &Entity<ReviewDetail>,
    marks: findings::Marks,
    offers: std::rc::Rc<Vec<findings::ActionOffer>>,
) -> findings::CardHandlers {
    let emit = |detail: &Entity<ReviewDetail>, event: fn(FindingId) -> DetailEvent| {
        let detail = detail.clone();
        let handler: FindingHandler = std::rc::Rc::new(move |id, _, cx| {
            let id = id.clone();
            detail.update(cx, |_, cx| cx.emit(event(id)));
        });
        handler
    };
    findings::CardHandlers {
        edit: edit_handler(detail),
        remove: remove_handler(detail),
        place: emit(detail, DetailEvent::PlaceUnmatched),
        keep: emit(detail, DetailEvent::KeepUnmatched),
        marks,
        offers,
        run: {
            let detail = detail.clone();
            std::rc::Rc::new(move |id, key, _, cx| {
                let (id, key) = (id.clone(), key.to_owned());
                detail.update(cx, |_, cx| cx.emit(DetailEvent::RunAction(id, key)));
            })
        },
    }
}

/// A diff side as the review model names it.
fn side_of(side: DiffSide) -> Side {
    match side {
        DiffSide::Original => Side::Original,
        _ => Side::Modified,
    }
}

/// A review side as the diff names it.
fn diff_side(side: Side) -> DiffSide {
    match side {
        Side::Original => DiffSide::Original,
        Side::Modified => DiffSide::Modified,
    }
}

/// The prefix of the identity of the marker drawn under a file's last line.
const END_MARKER: &str = "proofread-diff-end/";

/// The identity of the marker that says where one file's diff ends.
fn end_marker_id(path: &str) -> ElementId {
    ElementId::Name(format!("{END_MARKER}{path}").into())
}

/// The path an end marker's identity names, when it is one.
fn end_path(id: &ElementId) -> Option<String> {
    match id {
        ElementId::Name(name) => name.strip_prefix(END_MARKER).map(str::to_owned),
        _ => None,
    }
}

/// The line under a file's last line: the diff is over, and what comes next.
///
/// When it is painted it reports whether it lies wholly inside the viewport the
/// diff is clipped to: that is what "the end was visible" means to Automatic
/// coverage, so a marker that is laid out but scrolled out of view, or never
/// painted at all, is not an end the reviewer saw.
fn end_marker(path: String, detail: Entity<ReviewDetail>, cx: &mut App) -> gpui_kit::AnyElement {
    let text = format!("End of the diff of {path}");
    let reported = path.clone();
    div()
        .id(end_marker_id(&path))
        .role(Role::Label)
        .test_support()
        .aria_label(text.clone())
        .relative()
        .px_3()
        .py_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let viewport = window.content_mask().bounds;
                    let visible = bounds.size.height > px(0.)
                        && bounds.top() >= viewport.top()
                        && bounds.bottom() <= viewport.bottom();
                    detail.update(cx, |detail, cx| detail.end_painted(&reported, visible, cx));
                },
            )
            .absolute()
            .size_full(),
        )
        .child(text)
        .into_any_element()
}

/// The identity of the card a line thread is drawn in beneath its line.
/// The focus handle of a thread's card in the diff, made on first use. When the
/// keyboard moves into the card, the diff scrolls to the card's line, so a
/// control on the card is never left below the fold.
fn card_focus(
    detail: &Entity<ReviewDetail>,
    id: &ThreadId,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::FocusHandle {
    detail.update(cx, |this, cx| {
        if let Some((handle, _)) = this.card_focus.get(id.as_str()) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        let thread = id.clone();
        let subscription = cx.on_focus_in(&handle, window, move |this, _, cx| {
            this.bring_thread_into_view(&thread, cx);
        });
        this.card_focus
            .insert(id.as_str().to_owned(), (handle.clone(), subscription));
        handle
    })
}

fn thread_card_id(id: &ThreadId) -> ElementId {
    ElementId::Name(format!("proofread-thread/{}", id.as_str()).into())
}

fn reply_handler(detail: &Entity<ReviewDetail>) -> ThreadHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let id = id.clone();
        detail.update(cx, |_, cx| cx.emit(DetailEvent::ReplyTo(id)));
    })
}

fn settle_handler(detail: &Entity<ReviewDetail>) -> discussion::SettleHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, how, _, cx| {
        let id = id.clone();
        detail.update(cx, |_, cx| cx.emit(DetailEvent::SettleReply(id, how)));
    })
}

fn select_handler(detail: &Entity<ReviewDetail>) -> ThreadHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let id = id.clone();
        detail.update(cx, |_, cx| cx.emit(DetailEvent::SelectThread(id)));
    })
}

/// The identity of the card a line finding is drawn in beneath its line.
fn line_card_id(id: &FindingId) -> ElementId {
    ElementId::Name(format!("proofread-finding/{}", id.as_str()).into())
}

impl ReviewDetail {
    /// The diff, with the private findings drawn at their lines.
    ///
    /// A line finding is shown beneath the line it was written on, in the
    /// side's own numbering; the diff's own add control writes a new one.
    fn render_diff(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // A reviewer at laptop width must be able to read a whole changed line:
        // each half of a side-by-side diff is about 500 px there, so a long line
        // wraps onto further rows (one numbered line, drawn over several rows)
        // instead of being cut off at the edge with nothing to say it goes on.
        // A change with no text still needs its meaning in the diff's own file
        // header: a mode change would otherwise read "+0 −0" and nothing more.
        let notes: std::collections::HashMap<String, String> = self
            .shown
            .as_ref()
            .map(|shown| {
                shown
                    .entries
                    .iter()
                    .filter_map(|entry| {
                        let note = entry.change().header_note()?;
                        Some((entry.path().to_owned(), note.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let diff = Diff::new(&self.diff)
            .soft_wrap(true)
            .render_header_title_suffix(move |file, _, cx| {
                let note = notes.get(file.path().as_ref()).cloned();
                div()
                    .id(format!("proofread-header-note/{}", file.path()))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(note.clone().unwrap_or_default())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .children(note)
            })
            .gutter_markers(self.current_change_markers())
            .render_gutter_marker(|marker, _, cx| {
                // A shape in the lane beside the line numbers, not a colour: the
                // marker reads the same in any theme and to assistive technology.
                div()
                    .id(marker.id().clone())
                    .role(Role::Label)
                    .test_support()
                    .aria_label(marker.label().clone())
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .text_color(cx.theme().primary)
                    .child(Icon::new(IconName::ChevronRight).size_3())
            });
        let lines: Vec<Finding> = self
            .findings
            .iter()
            .flatten()
            .filter(|finding| matches!(finding.shown(), Shown::Line(..)))
            .cloned()
            .collect();
        let mut annotations: Vec<DiffAnnotation> = lines
            .iter()
            .filter_map(|finding| match finding.shown() {
                Shown::Line(file, line) => Some(DiffAnnotation::line(
                    line_card_id(finding.id()),
                    DiffLinePosition::new(
                        file.path().to_owned(),
                        diff_side(line.side()),
                        line.line(),
                    ),
                )),
                _ => None,
            })
            .collect();
        let shown_threads: Vec<ShownThread> = self
            .threads
            .iter()
            .flatten()
            .filter(|shown| matches!(shown.placement, Placement::Line { .. }))
            .cloned()
            .collect();
        annotations.extend(
            shown_threads
                .iter()
                .filter_map(|shown| match &shown.placement {
                    Placement::Line { path, side, line } => Some(DiffAnnotation::line(
                        thread_card_id(shown.thread.id()),
                        DiffLinePosition::new(path.clone(), diff_side(*side), *line),
                    )),
                    _ => None,
                }),
        );
        // Where the one file on screen ends, said under its last line: the
        // end of its diff is a thing a reviewer can see and, by its label, a
        // check can find.
        let end = self.end_of_diff();
        annotations.extend(
            end.as_ref().map(|(path, position)| {
                DiffAnnotation::line(end_marker_id(path), position.clone())
            }),
        );
        let detail = cx.entity();
        let adding = detail.clone();
        let ending = detail.clone();
        let focusing = detail.clone();
        let cards = std::rc::Rc::new(lines.clone());
        let thread_cards = std::rc::Rc::new(shown_threads);
        let reply = reply_handler(&detail);
        let choose = select_handler(&detail);
        let settle = settle_handler(&detail);
        let handlers = card_handlers(&detail, self.marks.clone(), self.actions.clone());
        let diff =
            diff.annotations(annotations)
                .render_annotation(move |annotation, window, cx| {
                    if let Some(path) = end_path(annotation.id()) {
                        return end_marker(path, ending.clone(), cx);
                    }
                    if let Some(shown) = thread_cards
                        .iter()
                        .find(|shown| &thread_card_id(shown.thread.id()) == annotation.id())
                    {
                        let focus = card_focus(&focusing, shown.thread.id(), window, cx);
                        return div()
                            .id(ElementId::Name(
                                format!("proofread-thread-focus/{}", shown.thread.id().as_str())
                                    .into(),
                            ))
                            .track_focus(&focus)
                            .child(discussion::card(
                                "thread",
                                shown,
                                reply.clone(),
                                choose.clone(),
                                settle.clone(),
                                cx,
                            ))
                            .into_any_element();
                    }
                    let found = cards
                        .iter()
                        .find(|finding| &line_card_id(finding.id()) == annotation.id());
                    match found {
                        Some(finding) => findings::card("finding", finding, &handlers, cx),
                        None => div().into_any_element(),
                    }
                });
        if self.findings.is_none() {
            return diff;
        }
        diff.on_add_annotation(move |range, _, cx| {
            let pick = LinePick {
                path: range.path().to_string(),
                side: side_of(range.end_side()),
                line: range.end(),
            };
            adding.update(cx, |_, cx| cx.emit(DetailEvent::WriteOnLine(Some(pick))));
        })
    }

    /// The last source line of the selected file's diff and the path it is in,
    /// where the pane shows that one file alone.
    fn end_of_diff(&self) -> Option<(String, DiffLinePosition)> {
        if !self.files_listed || self.diff_holds == DiffHolds::Everything {
            return None;
        }
        let shown = self.shown.as_ref()?;
        let file = shown.files.get(shown.selected_file)?;
        let (side, line) = file.last_line?;
        Some((
            file.path.clone(),
            DiffLinePosition::new(file.path.clone(), diff_side(side), line),
        ))
    }

    /// A marker beside each line of the change the reviewer is on, on whichever
    /// sides it touches.
    fn current_change_markers(&self) -> Vec<DiffGutterMarker> {
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return Vec::new();
        };
        let Some(change) = file.changes.get(shown.selected_change) else {
            return Vec::new();
        };
        let mut markers = Vec::new();
        for (side, span) in [
            (DiffSide::Original, change.original()),
            (DiffSide::Modified, change.modified()),
        ] {
            for line in span.start()..span.start() + span.len() {
                let id = format!("proofread-current-change/{side:?}/{line}");
                markers.push(
                    DiffGutterMarker::new(
                        ElementId::Name(id.into()),
                        DiffLinePosition::new(file.path.clone(), side, line),
                    )
                    .with_label("Current change"),
                );
            }
        }
        markers
    }

    /// The coverage strip: the mode, the total and who made it, the selected
    /// file's own state, and the commands that mark and unmark it.
    ///
    /// Coverage is the reviewer's private progress and says nothing about
    /// whether the change is good, so the strip says it is not approval. With
    /// coverage off only the mode control is left.
    fn render_coverage_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(view) = self.coverage.as_ref() else {
            return div().into_any_element();
        };
        let mode = view.mode;
        let toggle = |id: &'static str,
                      label: &'static str,
                      name: &'static str,
                      tip: &'static str,
                      choice: CoverageMode| {
            let selected = choice == mode;
            Button::new(id)
                .xsmall()
                .ghost()
                .label(label)
                .accessibility_label(name)
                .tooltip(tip)
                .selected(selected)
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    if !selected {
                        cx.emit(DetailEvent::SetCoverageMode(choice));
                    }
                }))
        };
        let selected = self.selected_file_id();
        let state = selected
            .as_ref()
            .and_then(|file| view.marks.get(file))
            .cloned();
        let mut strip = div()
            .id("proofread-coverage-strip")
            .role(Role::Group)
            .test_support()
            .aria_label("File coverage")
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("proofread-coverage-label")
                    .role(Role::Label)
                    .test_support()
                    .aria_label("Coverage is your private progress, not approval")
                    .child("Coverage:"),
            )
            .child(toggle(
                "proofread-coverage-manual",
                "Manual",
                if mode == CoverageMode::Manual {
                    "Coverage is Manual: you mark each file reviewed yourself"
                } else {
                    "Switch coverage to Manual"
                },
                "You mark each file reviewed · Ctrl+Alt+M switches coverage on or off",
                CoverageMode::Manual,
            ))
            .child(toggle(
                "proofread-coverage-automatic",
                "Automatic",
                if mode == CoverageMode::Automatic {
                    "Coverage is Automatic: moving on from a file whose end you saw marks it reviewed"
                } else {
                    "Switch coverage to Automatic"
                },
                "Moving on from a file marks it reviewed once the end of its diff was on screen. \
                 Mere selection never does",
                CoverageMode::Automatic,
            ))
            .child(toggle(
                "proofread-coverage-off",
                "Off",
                if mode == CoverageMode::Off {
                    "Coverage is Off: nothing is shown or collected"
                } else {
                    "Switch coverage off"
                },
                "Show and collect no coverage. Marks already made are kept · Ctrl+Alt+M",
                CoverageMode::Off,
            ));
        if !mode.is_shown() {
            strip = strip.child(
                div()
                    .id("proofread-coverage-off-note")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Coverage is off. Marks you made are kept.")
                    .child("Coverage is off. Marks you made are kept."),
            );
            return strip.into_any_element();
        }
        if let Some(progress) = &view.progress {
            let phrase = progress.phrase();
            strip = strip.child(
                div()
                    .id("proofread-coverage-total")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(phrase.clone())
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(phrase),
            );
        }
        if let Some(state) = state {
            let (text, reviewed) = (state.describe(), state.is_reviewed());
            strip = strip.child(
                div()
                    .id("proofread-coverage-file")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .child(text),
            );
            if mode == CoverageMode::Automatic
                && !reviewed
                && let Some(rule) = self.automatic_rule_note()
            {
                strip = strip.child(
                    div()
                        .id("proofread-coverage-rule")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(rule)
                        .child(rule),
                );
            }
            if !reviewed
                && let Some(file) = selected.as_ref().filter(|file| view.held.contains(file))
            {
                let file = file.clone();
                let words = "You unreviewed this; analyzers will not mark it";
                strip = strip
                    .child(
                        div()
                            .id("proofread-coverage-hold")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(format!("{words}. Allow lets them mark it again."))
                            .text_color(theme.foreground)
                            .child(format!("\u{2298} {words} \u{b7}")),
                    )
                    .child(
                        Button::new("proofread-allow-analyzers")
                            .xsmall()
                            .ghost()
                            .label("Allow")
                            .accessibility_label("Allow analyzers to mark this file reviewed again")
                            .tooltip(
                                "Let a later analyzer run mark this file again. Marking it \
                                 yourself with r also ends this",
                            )
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.emit(DetailEvent::AllowAnalyzers(file.clone()));
                            })),
                    );
            }
            strip = strip.child(if reviewed {
                Button::new("proofread-unmark-reviewed")
                    .xsmall()
                    .ghost()
                    .label("Unmark")
                    .accessibility_label("Unmark this file: it is no longer reviewed")
                    .tooltip("Remove the reviewed mark from this file · press u")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(UnmarkReviewed.boxed_clone(), cx);
                    })
            } else {
                Button::new("proofread-mark-reviewed")
                    .xsmall()
                    .ghost()
                    .label("Mark reviewed · next file")
                    .accessibility_label("Mark this file reviewed and go to the next file")
                    .tooltip(
                        "Mark this file reviewed, then go to the next file that is not · press r",
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(MarkReviewedAndNext.boxed_clone(), cx);
                    })
            });
        }
        if let Some(notice) = &view.notice {
            strip = strip.child(
                div()
                    .id("proofread-coverage-notice")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(notice.clone())
                    .text_color(theme.foreground)
                    .child(notice.clone()),
            );
        }
        strip.into_any_element()
    }

    /// What leaving the selected file will do under the automatic rule.
    fn automatic_rule_note(&self) -> Option<&'static str> {
        let file = self.selected_file_id()?;
        if self.end_of_diff().is_none() {
            return Some("No diff end: mark it");
        }
        let visit = self.visit.as_ref().filter(|visit| visit.file == file);
        Some(match visit {
            Some(visit) if visit.unmarked => "Unmarked: not re-marked",
            Some(visit) if visit.end_shown => "End shown: marks on leaving",
            _ => "End not shown yet",
        })
    }

    /// The finding commands, with the reminder that findings are private.
    ///
    /// The commands are always in view when a draft is open, so writing one is
    /// discoverable without knowing a key; each says its key in its tooltip.
    fn render_finding_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let write = |id: &'static str,
                     label: &'static str,
                     name: &'static str,
                     tip: &'static str,
                     event: DetailEvent,
                     cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .ghost()
                .label(label)
                .accessibility_label(name)
                .tooltip(tip)
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(event.clone())))
        };
        div()
            .id("proofread-findings-strip")
            .role(Role::Group)
            .test_support()
            .aria_label("Private findings")
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("proofread-findings-privacy")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(PRIVATE_NOTE)
                    .child("Write a private finding:"),
            )
            .child(write(
                "proofread-finding-write-line",
                "On a line",
                "Write a private finding on the selected line",
                "Select a line first: its number, or Shift+Down in the diff. Ctrl+Alt+L",
                DetailEvent::WriteOnLine(None),
                cx,
            ))
            .child(write(
                "proofread-finding-write-file",
                "On this file",
                "Write a private finding on this file",
                "Ctrl+Alt+F",
                DetailEvent::WriteOnFile,
                cx,
            ))
            .child(write(
                "proofread-finding-write-comparison",
                "On the comparison",
                "Write a private finding on the whole comparison",
                "Ctrl+Alt+C",
                DetailEvent::WriteOnComparison,
                cx,
            ))
    }

    /// The findings about the selected file as a whole, above its diff.
    ///
    /// They are drawn here rather than in the diff because a file with no text
    /// diff (a rename, a binary file, one too large to load) has no diff to hold
    /// them, and a finding about a file must be visible on every kind of file.
    fn render_file_findings(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let all = self.findings.as_ref()?;
        let file = self.selected_file_id()?;
        let here: Vec<&Finding> = all
            .iter()
            .filter(|finding| match finding.shown() {
                Shown::File(context) | Shown::Unmatched(Some(context)) => context.file() == &file,
                _ => false,
            })
            .collect();
        if here.is_empty() {
            return None;
        }
        let detail = cx.entity();
        let mut list = div()
            .id("proofread-file-findings")
            .role(Role::Group)
            .test_support()
            .aria_label("Private findings about this file")
            .flex_shrink_0()
            .flex()
            .flex_col()
            .max_h(rems(14.))
            .overflow_y_scrollbar();
        let handlers = card_handlers(&detail, self.marks.clone(), self.actions.clone());
        for finding in here {
            list = list.child(findings::card("file-finding", finding, &handlers, cx));
        }
        Some(list.into_any_element())
    }

    /// The forge threads about the selected file as a whole, above its diff.
    ///
    /// They are drawn here for the reason a file's private findings are: a
    /// file with no text diff has no diff to hold them.
    fn render_file_threads(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let path = self.selected_file_path()?;
        let here: Vec<&ShownThread> = self
            .threads
            .iter()
            .flatten()
            .filter(|shown| matches!(&shown.placement, Placement::File { path: found } if found == &path))
            .collect();
        if here.is_empty() {
            return None;
        }
        let detail = cx.entity();
        let mut list = div()
            .id("proofread-file-threads")
            .role(Role::Group)
            .test_support()
            .aria_label(format!("{} threads about this file", self.thread_provider))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .max_h(rems(8.))
            .overflow_y_scrollbar();
        for shown in here {
            list = list.child(discussion::card(
                "file-thread",
                shown,
                reply_handler(&detail),
                select_handler(&detail),
                settle_handler(&detail),
                cx,
            ));
        }
        Some(list.into_any_element())
    }

    /// The summary of the selected file when the text comparison cannot show it.
    fn selected_no_text_summary(&self) -> Option<String> {
        let shown = self.shown.as_ref()?;
        let file = shown.files.get(shown.selected_file)?;
        // The summary leads with the path; the banner above says the kind of
        // change and why there is no text.
        file.unsupported.clone()
    }

    /// The row of the file the region is on, as the list says it.
    fn selected_entry(&self) -> Option<FileEntry> {
        let shown = self.shown.as_ref()?;
        shown.entries.get(shown.selected_file).cloned()
    }

    /// The selected file's path, whole where it fits and shortened in the
    /// middle, never at the end, where it does not; the full path is its tooltip.
    fn render_selected_path(path: &str, id: &'static str, cx: &App) -> impl IntoElement {
        let full = path.to_owned();
        div()
            .id(id)
            .test_support()
            .aria_label(path.to_owned())
            .min_w_0()
            .flex_shrink(2.)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .font_medium()
            .text_color(cx.theme().foreground)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            })
            .child(path.to_owned())
    }

    /// The header of the one file on screen where the file list is the
    /// navigator: its path alone for a plain edit, which speaks through its diff.
    fn render_file_path_row(path: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .flex()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(Self::render_selected_path(
                path,
                "proofread-selected-path",
                cx,
            ))
    }

    /// What the selected file is and what kind of change it is, above its
    /// diff. The path has the line to itself where the description would crowd
    /// it: the description wraps onto the next line instead of cutting the path
    /// short, and the kind of change — the part an empty-looking diff would
    /// hide — is never truncated.
    fn render_file_banner(
        entry: &FileEntry,
        names_path: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let tooltip = entry.tooltip();
        // Where the caption's row already names the file, this does not again.
        let path = Self::render_selected_path(
            entry.path(),
            if names_path {
                "proofread-selected-path"
            } else {
                "proofread-banner-path"
            },
            cx,
        );
        div()
            .id("proofread-file-banner")
            .role(Role::Status)
            .test_support()
            .aria_label(entry.label())
            .flex_shrink_0()
            .flex()
            .flex_col()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(rems(1.))
                            .text_center()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(entry.change().glyph()),
                    )
                    .child(path)
                    .child(
                        div()
                            .min_w_0()
                            .text_color(theme.muted_foreground)
                            .child(entry.change().kind().to_owned()),
                    ),
            )
            .when_some(
                entry.change().reason().map(str::to_owned),
                |this, reason| {
                    // Why there is no text diff, in the selected file's own band: it
                    // is not an empty diff and not an unchanged file.
                    this.child(
                        div()
                            .id("proofread-no-text-diff")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(reason.clone())
                            .pl(rems(1.5))
                            .text_color(theme.muted_foreground)
                            .child(reason),
                    )
                },
            )
    }

    /// A bounded summary of the files the built-in text comparison cannot show.
    ///
    /// It describes the comparison, not the file being read: it counts them,
    /// names them, and each row goes to its file. The selected file's own notice
    /// is drawn where its diff would be.
    fn render_unsupported(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let path_of = |file: &FileId| {
            self.shown
                .as_ref()
                .and_then(|shown| shown.files.iter().find(|held| &held.file == file))
                .map_or_else(|| file.as_str().to_owned(), |held| held.path.clone())
        };
        let names: Vec<String> = self
            .unsupported
            .iter()
            .map(|unsupported| path_of(&unsupported.file))
            .collect();
        let count = names.len();
        let heading = format!(
            "Without a text diff · {count} {}: {}",
            if count == 1 { "file" } else { "files" },
            names.join(", ")
        );
        let mut rows = div().flex().flex_col().max_h_20().overflow_y_scrollbar();
        for unsupported in &self.unsupported {
            let file = unsupported.file.clone();
            rows = rows.child(
                div()
                    .id(format!(
                        "proofread-unsupported-artifact/{}",
                        unsupported.file.as_str()
                    ))
                    .role(Role::Status)
                    .test_support()
                    .aria_label(unsupported.summary.clone())
                    .cursor_pointer()
                    .whitespace_normal()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_file(&file, cx);
                    }))
                    .child(unsupported.summary.clone()),
            );
        }
        // The observed element is the band itself: a scroll owner wraps its
        // element, so the band's id must not sit inside it.
        div()
            .id("proofread-unsupported-artifacts")
            .role(Role::Group)
            .test_support()
            .aria_label("Artifacts not shown as text")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("proofread-unsupported-heading")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(heading.clone())
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(heading),
            )
            .child(rows)
    }

    /// What replaces the diff when the selected file has none.
    ///
    /// The diff under it would be its neighbours', so this covers it: it says
    /// what the file is, and where to go next.
    fn render_no_text_notice(&self, summary: String, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("proofread-selected-no-text")
            .role(Role::Status)
            .test_support()
            .aria_label(format!("No text diff for this file. {summary}"))
            .flex()
            .flex_col()
            .flex_1()
            .gap_2()
            .p_4()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().text_color(theme.foreground).child(summary))
            .child("There is no text diff for this file. ] next file · [ previous file · Ctrl+G go to a file")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{ChangedLines, LineSpan};

    /// One comparison identity that is ordered by its index.
    fn comparison(index: usize) -> ComparisonId {
        ComparisonId::new(format!("git/{index:040}"))
    }

    /// A position naming one file by identity and path, at `change`.
    fn position(change: usize) -> DetailPosition {
        DetailPosition {
            file: Some(FileId::new(format!("git/file/{change}"))),
            path: Some(format!("src/{change}.rs")),
            change,
        }
    }

    /// One file of a comparison, with `changes` changed groups.
    fn file(path: &str, changes: usize) -> ShownFile {
        ShownFile {
            file: FileId::new(format!("git/file/{path}")),
            path: path.to_owned(),
            changes: (0..changes)
                .map(|index| {
                    ChangedLines::new(LineSpan::new(index + 1, 1), LineSpan::new(index + 1, 1))
                })
                .collect(),
            unsupported: None,
            summary: None,
            last_line: None,
        }
    }

    #[test]
    fn a_position_is_remembered_and_recalled_by_its_comparison() {
        let mut memory = PositionMemory::default();
        memory.remember(&comparison(1), position(2));
        assert_eq!(memory.recall(&comparison(1)), Some(&position(2)));
        assert_eq!(memory.recall(&comparison(2)), None);
    }

    #[test]
    fn the_least_recently_left_comparison_is_forgotten_past_the_bound() {
        let mut memory = PositionMemory::default();
        for index in 0..REMEMBERED_COMPARISONS {
            memory.remember(&comparison(index), position(index));
        }
        assert_eq!(memory.entries.len(), REMEMBERED_COMPARISONS);
        assert!(memory.recall(&comparison(0)).is_some());

        // One more comparison leaves the oldest one behind and nothing else.
        memory.remember(&comparison(REMEMBERED_COMPARISONS), position(1));
        assert_eq!(memory.entries.len(), REMEMBERED_COMPARISONS);
        assert_eq!(memory.recall(&comparison(0)), None);
        assert!(memory.recall(&comparison(1)).is_some());
        assert!(memory.recall(&comparison(REMEMBERED_COMPARISONS)).is_some());
    }

    #[test]
    fn leaving_a_comparison_again_makes_its_position_the_most_recent() {
        let mut memory = PositionMemory::default();
        for index in 0..REMEMBERED_COMPARISONS {
            memory.remember(&comparison(index), position(index));
        }
        // The oldest comparison is left again at a new position: it becomes the
        // newest entry, so the comparison that was second oldest is evicted.
        memory.remember(&comparison(0), position(9));
        memory.remember(&comparison(REMEMBERED_COMPARISONS), position(1));
        assert_eq!(memory.recall(&comparison(0)), Some(&position(9)));
        assert_eq!(memory.recall(&comparison(1)), None);
    }

    #[test]
    fn forgetting_clears_every_remembered_position() {
        let mut memory = PositionMemory::default();
        memory.remember(&comparison(1), position(1));
        memory.remember(&comparison(2), position(2));
        memory.forget_all();
        assert_eq!(memory.recall(&comparison(1)), None);
        assert_eq!(memory.recall(&comparison(2)), None);
    }

    #[test]
    fn a_position_resolves_its_file_by_identity_before_path() {
        let files = vec![file("a.rs", 1), file("b.rs", 3)];
        // The identity names the second file; a path that names the first does
        // not override it.
        let named = DetailPosition {
            file: Some(files[1].file.clone()),
            path: Some("a.rs".to_owned()),
            change: 1,
        };
        assert_eq!(resolve_position(&files, &named), Some((1, 1, true)));
    }

    #[test]
    fn a_position_whose_identity_is_gone_falls_back_to_its_path() {
        // A rename changes the file identity; the display path still names the
        // file the reviewer was reading.
        let files = vec![file("a.rs", 1), file("renamed.rs", 2)];
        let renamed = DetailPosition {
            file: Some(FileId::new("git/file/old-a.rs")),
            path: Some("renamed.rs".to_owned()),
            change: 2,
        };
        assert_eq!(resolve_position(&files, &renamed), Some((1, 1, true)));
    }

    #[test]
    fn a_position_that_names_nothing_there_falls_back_to_the_first_file() {
        let files = vec![file("a.rs", 1), file("b.rs", 1)];
        let missing = DetailPosition {
            file: Some(FileId::new("git/file/gone.rs")),
            path: Some("gone.rs".to_owned()),
            change: 4,
        };
        assert_eq!(resolve_position(&files, &missing), Some((0, 0, false)));
    }

    #[test]
    fn a_change_beyond_the_file_falls_back_to_its_last_change() {
        let files = vec![file("a.rs", 2), file("b.rs", 4)];
        let beyond = DetailPosition {
            file: Some(files[1].file.clone()),
            path: None,
            change: 9,
        };
        assert_eq!(resolve_position(&files, &beyond), Some((1, 3, true)));
        // A file with no changed group has no change to land on.
        let empty = vec![file("a.rs", 0)];
        let named = DetailPosition {
            file: Some(empty[0].file.clone()),
            path: None,
            change: 3,
        };
        assert_eq!(resolve_position(&empty, &named), Some((0, 0, true)));
    }

    #[test]
    fn a_comparison_with_no_file_has_no_position_to_resolve() {
        assert_eq!(resolve_position(&[], &position(0)), None);
    }

    #[test]
    fn a_landing_intent_belongs_to_the_one_selection_it_precedes() {
        let mut landing = Some(Landing {
            position: position(1),
            claimed: false,
        });
        // The selection it precedes claims it, and the presentation consumes it.
        claim_landing(&mut landing);
        assert_eq!(
            landing.as_ref().map(|intent| intent.position.clone()),
            Some(position(1))
        );
        assert!(landing.as_ref().is_some_and(|intent| intent.claimed));

        // A second comparison started before that presentation discards it: the
        // destination was chosen for a selection the reviewer abandoned.
        claim_landing(&mut landing);
        assert!(landing.is_none());

        // A selection with no destination is ordinary.
        claim_landing(&mut landing);
        assert!(landing.is_none());
    }

    #[test]
    fn a_landing_at_a_path_names_that_path_and_the_first_change() {
        // The constructor a follow row uses: no identity (it survives a rename
        // only as a path) and the file's first change.
        let position = DetailPosition::at_path("src/lib.rs");
        assert_eq!(position.file, None);
        assert_eq!(position.path.as_deref(), Some("src/lib.rs"));
        assert_eq!(position.change, 0);
    }
}
