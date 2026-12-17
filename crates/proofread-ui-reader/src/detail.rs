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
    button::ButtonVariants as _, button::Toggle, button::ToggleGroup, button::ToggleVariants as _,
    checkbox::Checkbox, diff::Diff, diff::DiffAnnotation, diff::DiffEvent, diff::DiffFile,
    diff::DiffGutterMarker, diff::DiffLinePosition, diff::DiffLineRange, diff::DiffSide,
    diff::DiffState, menu::DropdownMenu as _, menu::PopupMenuItem, scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    rems,
};
use proofread_comparison::Side;
use proofread_coverage::{ChangeIdentity, CoverageMode};
use proofread_review::{
    Comparison, ComparisonId, ComparisonTools, ComposerPlace, FileId, Finding, FindingId,
    ReviewKey, Shown,
};
use proofread_review_discussion::{Placement, ThreadId};

mod bar_fit;
mod cards;
mod narrow;
mod selection;
pub mod threads;
mod tool_controls;

pub use narrow::{NarrowAsk, NarrowBar};
use tool_controls::ToolChoices;
pub use tool_controls::{FollowControl, ToolChoice};

use crate::composer::{self, ComposerView, Scope, Site};
use crate::coverage::{CoverageView, FileMark};
use crate::files::FileEntry;
use crate::pick::LinePick;
use crate::presentation::{ComparisonPresentation, ShownFile};
use crate::scroll::{self, Layout, ReadFile, ReadingScroll};
use crate::{
    DETAIL_KEY_CONTEXT, GoToFile, ShowNextChange, ShowNextFile, ShowPreviousChange,
    ShowPreviousFile, SwitchDiffLayout, SwitchFilesView, WORKSPACE_KEY_CONTEXT,
};
use gpui_kit::Action as _;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use proofread_keys::key_text;
use proofread_ui_discussion::discussion::{self, ShownThread, ThreadHandler};
use proofread_ui_discussion::thread_card::{ReplyView, StageKind};
use proofread_ui_findings::finding_card::FindingHandler;
use proofread_ui_findings::finding_card::{self, CardHandlers, Frame};
use proofread_ui_findings::per_file;
use proofread_ui_findings::words as finding_words;

/// How many comparisons' navigation positions are remembered at once.
///
/// The memory is bounded because one repository can be browsed for thousands
/// of commits: past this many, the least recently left comparison is forgotten
/// and falls back to its first file and change.
const REMEMBERED_COMPARISONS: usize = 64;

/// What the workspace says of a file whose content the reader cannot show yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileNote {
    /// The content could not be read, and this says why.
    Problem(String),
    /// The content could not be read, this says why, and the reviewer can ask
    /// for it again: the header offers Retry, which sends
    /// [`DetailEvent::RetryRead`].
    Failed(String),
    /// The content is being read now.
    BeingRead,
}

/// The files the workspace has something to say about, by comparison and file.
pub type FileNotes = std::collections::HashMap<(ComparisonId, FileId), FileNote>;

/// What the detail region asks the workspace to do: about private findings,
/// threads and how the diff is read.
///
/// The region draws the controls and the findings it is given; the draft
/// itself belongs to the workspace, which answers these requests.
#[derive(Clone, Debug)]
pub enum DetailEvent {
    /// Write a finding on the selected line (`None`) or on a given one.
    WriteOnLine(Option<LinePick>),
    /// Write a finding on the selected file.
    WriteOnFile,
    /// Write a finding on the whole comparison.
    WriteOnComparison,
    /// Change the words of an existing finding.
    Edit(FindingId),
    /// The reviewer chose what the open composer's finding is about.
    ComposerScope(Scope),
    /// The reviewer saved the open composer's words as a finding.
    ComposerSave,
    /// The reviewer threw the open composer's words away.
    ComposerDiscard,
    /// The reviewer closed the open composer, keeping its words.
    ComposerClose,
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
    /// The reviewer settled a reply whose send was never confirmed.
    SettleReply(ThreadId, discussion::ReplySettle),
    /// The reviewer asked to see exactly what the open reply will post.
    ReplyReview,
    /// The reviewer confirmed the reply: post it, once.
    ReplyPost,
    /// The reviewer went back from the confirmation to the field.
    ReplyBack,
    /// The reviewer closed the reply field, keeping its text.
    ReplyClose,
    /// The reviewer asked to connect an account for the reply.
    ReplyConnect(ThreadId),
    /// The reviewer allows analyzers to mark this file again.
    AllowAnalyzers(FileId),
    /// The reviewer asked again for the content of a file that could not be
    /// read ([`FileNote::Failed`]).
    RetryRead(FileId),
    /// The reviewer chose how the diff is read: one file at a time or every file
    /// in one scroll, and unified or split. The choice is the reviewer's, not a
    /// review's, so the workspace remembers it.
    ReadingChoicesChanged,
    /// The reviewer asked, from the narrow bar, for a view the workspace opens.
    Narrow(NarrowAsk),
    /// The reviewer pressed the bar's control to follow the file, or to leave it.
    FollowFile,
    /// The reviewer used the Reviewed control in the header of the file at this
    /// path: mark it Reviewed (`true`) or remove the mark.
    ChooseReviewed { path: String, reviewed: bool },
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

impl DetailEvent {
    /// Whether the ask names something of one review's draft — a finding, the
    /// line or file it is written on, the Reviewed mark of one of its files, a
    /// thread, the reply under one, or the open composer's words.
    ///
    /// Such a name is only unique within its review: each draft has a
    /// `finding-1`, and two reviews can show the same path, thread or open
    /// composer. The review whose drawing asked it must therefore answer it,
    /// which is what [`DetailAsk::review`] carries. The composer belongs here
    /// too: after a switch the region holds the new review's composer, so an
    /// ask drawn from the old one's would save, discard or close the wrong
    /// words.
    ///
    /// The rest are about how the reviewer reads (the layout, the narrow bar,
    /// following a file, reading a file again) or carry the review they belong
    /// to themselves.
    pub fn names_a_draft_target(&self) -> bool {
        match self {
            DetailEvent::WriteOnLine(_)
            | DetailEvent::WriteOnFile
            | DetailEvent::WriteOnComparison
            | DetailEvent::Edit(_)
            | DetailEvent::Remove(_)
            | DetailEvent::RunAction(..)
            | DetailEvent::PlaceUnmatched(_)
            | DetailEvent::KeepUnmatched(_)
            | DetailEvent::ChooseReviewed { .. }
            | DetailEvent::AllowAnalyzers(_)
            | DetailEvent::ComposerScope(_)
            | DetailEvent::ComposerSave
            | DetailEvent::ComposerDiscard
            | DetailEvent::ComposerClose
            | DetailEvent::ReplyTo(_)
            | DetailEvent::SelectThread(_)
            | DetailEvent::SettleReply(..)
            | DetailEvent::ReplyReview
            | DetailEvent::ReplyPost
            | DetailEvent::ReplyBack
            | DetailEvent::ReplyClose
            | DetailEvent::ReplyConnect(_) => true,
            DetailEvent::ReadingChoicesChanged
            | DetailEvent::Narrow(_)
            | DetailEvent::FollowFile
            | DetailEvent::RetryRead(_)
            | DetailEvent::LeftAfterItsEnd { .. } => false,
        }
    }
}

/// What the detail region asks, with the review whose drawing asked it.
///
/// A control is drawn for the review the region holds in that frame, and a
/// click or key can reach it after the region has been handed another review's
/// draft: B is on screen before the frame that draws it, while the controls on
/// show are still A's. Draft-local names (`finding-1`, a path, a thread id)
/// collide between reviews, so the owner captured where the control was drawn —
/// not read when the ask arrives — lets the workspace refuse an ask that
/// belongs to a review it no longer has open.
#[derive(Clone, Debug)]
pub struct DetailAsk {
    /// The review whose drawing made the ask, when it belonged to one. `None`
    /// for a comparison no draft belongs to (a commit, the sample).
    pub review: Option<ReviewKey>,
    /// What was asked.
    pub event: DetailEvent,
}

/// What the detail region asks of the plugin work that belongs to the
/// comparison on screen. The workspace applies it to the extension host, which
/// only the workspace talks to.
#[derive(Clone, Debug)]
pub enum PluginIntent {
    /// The reviewer chose the tool that shows the comparison: a loaded plugin's
    /// contribution, by its id, or the built-in text tool (`None`).
    ToolSelected(Option<String>),
    /// The detail now shows this comparison and, once one is selected, this
    /// file. Plugin work for anything the detail showed before is stale.
    ///
    /// Without a file it is sent before the detail's own fallible preparation,
    /// so a failure or an empty comparison cannot leave older plugin work live.
    ComparisonObserved {
        comparison: Comparison,
        file: Option<FileId>,
    },
    /// The detail left its comparison with nothing shown in its place yet: no
    /// plugin work may outlive it.
    ComparisonCleared,
}

/// Where the detail region sends its [`PluginIntent`]s.
///
/// The workspace applies each one before the call returns, not when effects
/// are next flushed as for an emitted [`DetailEvent`]: plugin work for a
/// comparison the detail has left must be gone by the frame that draws the
/// next one, and a chosen tool must show in that frame.
pub type PluginIntents = std::rc::Rc<dyn Fn(PluginIntent, &mut App)>;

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
}

/// How much a comparison changed: its files and its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeTotals {
    /// How many files changed.
    pub files: usize,
    /// How many lines were added.
    pub added: usize,
    /// How many lines were removed.
    pub removed: usize,
}

impl ChangeTotals {
    /// The totals as a sentence, for the bar's accessible name.
    pub fn sentence(self) -> String {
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
    /// Whether the reviewer is at the file itself, its header at the top of the
    /// scroll, rather than at one of its changes. It is not saved: a restart
    /// lands on the change.
    header: bool,
}

impl DetailPosition {
    /// A position saved by an earlier run: the file by identity and by the path
    /// it showed, and the ordinal of the change in it.
    pub fn restored(file: Option<FileId>, path: Option<String>, change: usize) -> Self {
        Self {
            file,
            path,
            change,
            header: false,
        }
    }

    /// The file's stable identity, when a file is selected.
    pub fn file(&self) -> Option<&FileId> {
        self.file.as_ref()
    }

    /// The path the selected file displays.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// The ordinal of the current change within the file.
    pub fn change(&self) -> usize {
        self.change
    }

    /// The position of one comparison's first change of the file at `path`.
    pub fn at_path(path: impl Into<String>) -> Self {
        Self {
            file: None,
            path: Some(path.into()),
            change: 0,
            header: false,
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

/// Whether something was drawn in the last frame, and whether the keyboard was
/// in it then.
#[derive(Clone, Copy, Default)]
struct Drawn {
    drawn: bool,
    held: bool,
}

/// The comparison detail region.
pub struct ReviewDetail {
    /// The retained Diff component state, which draws the files. Which files it
    /// holds, and where it is scrolled, is [`ReadingScroll`]'s to say.
    diff: Entity<DiffState>,
    /// The reading position and the scroll: the file at the top, the current
    /// change, and the files the diff holds.
    scroll: ReadingScroll,
    /// How the reviewer reads, which is theirs and not a review's.
    choices: ReadingChoices,
    /// Whether the main area is wide enough for a split diff.
    room_for_split: bool,
    /// Whether the switches fit beside the bar's current controls.
    bar_fit: bar_fit::BarFit,
    /// What the bar holds in place of the list column, while the window has none.
    narrow: Option<NarrowBar>,
    /// The follow-a-file control the workspace offers in the bar, when it does.
    follow: Option<FollowControl>,
    /// The files near the view whose content is read when it comes near.
    near_view: Vec<FileId>,
    /// The tools a comparison is presented through, shared with the background
    /// executor so a repository comparison is never prepared on the UI thread.
    tools: Arc<ComparisonTools>,
    /// The comparison tools loaded plugins offer, and the one selected, as the
    /// workspace last said. The workspace asks the host; the bar only offers.
    tool_choices: ToolChoices,
    /// Where the region's plugin intents go.
    plugin_intents: PluginIntents,
    /// What the workspace says of files whose content is not shown yet.
    file_notes: FileNotes,
    /// The comparison currently displayed, retained so file navigation can
    /// tell the workspace which explicitly selected artifact it is comparing.
    comparison: Option<Comparison>,
    /// The file the workspace was already told about; navigating within one
    /// file must not start a new plugin request.
    observed_file: Option<FileId>,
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
    /// The review whose draft the region was last given, and so whose controls
    /// the frame it draws belongs to. Every ask a drawn control makes carries
    /// it (see [`DetailAsk`]), so a control from a frame drawn for another
    /// review cannot be answered by the review now open.
    owner: Option<ReviewKey>,
    /// The private findings of the open draft, or `None` when no review draft
    /// is open (a commit, the sample) and findings are not offered.
    findings: Option<Vec<Finding>>,
    /// Where each of those findings stands.
    stands: finding_card::Stands,
    /// The actions loaded plugins offer on a finding, for its card.
    actions: std::rc::Rc<Vec<finding_card::ActionOffer>>,
    /// The GitHub threads of the review on screen, placed on this comparison,
    /// or `None` when the review has no thread discussion to show.
    threads: Option<Vec<ShownThread>>,
    /// The focus handle of each thread card in the diff, with the subscription
    /// that brings the card into view when the keyboard moves into it.
    card_focus: std::collections::HashMap<String, (gpui_kit::FocusHandle, Subscription)>,
    /// Where the pinned strip of whole-change findings is scrolled to.
    change_scroll: gpui_kit::ScrollHandle,
    /// The title of the provider those threads come from.
    thread_provider: String,
    /// The reply that is open under a thread.
    reply: Option<ReplyView>,
    /// Whether the reply was drawn in the last frame, and whether the keyboard
    /// was in it then.
    reply_drawn: Drawn,
    /// What the reply showed in the last frame it was drawn: the field, the
    /// wait or what will be posted.
    reply_stage: Option<StageKind>,
    /// Whether the reply must be on screen once it is drawn: it just opened or
    /// just changed what it shows.
    reply_reveal: bool,
    /// The long threads the reviewer opened in full.
    unfolded: std::collections::HashSet<String>,
    /// What the last thread command said, shown in the bar until replaced.
    thread_note: Option<String>,
    /// The line the reviewer last chose in the diff.
    ///
    /// Pressing a button elsewhere clears the diff's own selection, so a
    /// pointer user who chose a line and then reached for a command would
    /// otherwise lose it. It is dropped with the comparison and with the file.
    picked: Option<LinePick>,
    /// A line just selected from the keyboard that must be on screen: the next
    /// frame says whether it is, and the diff scrolls to it when it is not.
    reveal: Option<DiffLinePosition>,
    /// The composer that is open, and where it sits in the diff.
    composer: Option<ComposerView>,
    /// The places that hold words that are not a finding yet.
    waiting: Vec<ComposerPlace>,
    /// What the last finding command said, shown in the bar until it is replaced.
    notice: Option<String>,
    /// Whether the composer was drawn in the last frame, and whether the
    /// keyboard was in its words then.
    composer_drawn: Drawn,
    /// Whether the last change step crossed into another file, and which way.
    ///
    /// Stepping past a file's last change moves to the next file; the caption
    /// says so until the reviewer moves again, so the step is never a surprise.
    crossed: Option<Crossing>,
    /// The reviewer's coverage of the comparison, or `None` where there is no
    /// review to cover.
    coverage: Option<CoverageView>,
    /// What Automatic coverage has seen of the file on show, in Single file.
    visit: Option<Visit>,
    /// The files the diff holds as their header because they are Reviewed: a
    /// file is collapsed when it becomes Reviewed and opened when it stops
    /// being so, and what the reviewer opens or closes by hand in between
    /// stays as they left it.
    collapsed_by_mark: std::collections::HashSet<FileId>,
    /// A comparison was just presented and the first word of coverage on it has
    /// not come yet: what it collapses puts the reviewer's place back.
    restoring: bool,
    /// In a continuous scroll, the files that were above the top of the view at
    /// the last frame: each is judged once as it scrolls out.
    scrolled_out: std::collections::HashSet<FileId>,
    /// Files the reviewer unreviewed while they were on show: leaving them the
    /// next time marks nothing, as an unreview holds for the visit.
    not_remarked: std::collections::HashSet<FileId>,
    /// The change each file had when its end was last on screen.
    ends_seen: std::collections::HashMap<FileId, ChangeIdentity>,
    /// What a review update carries across for files it left identical.
    ends_carried: std::collections::HashMap<FileId, ChangeIdentity>,
    /// Whether the workspace's file list or file picker already tells which
    /// files have no text diff, so no comparison-wide band need.
    files_listed: bool,
    /// Whether the files on screen are a commit's: stacked like a review's,
    /// with no list beside them.
    history: bool,
    /// The paths whose change differs from before the last update.
    updated_paths: std::collections::BTreeSet<String>,
    /// The files a file filter keeps listed, with the comparison it was
    /// computed for, or `None` while every file is listed. It narrows the
    /// list and the stepping between files; nothing else (coverage, findings
    /// and the review's totals are about every file).
    listed: Option<(ComparisonId, std::collections::BTreeSet<FileId>)>,
    _diff_subscription: Subscription,
}

/// How the reviewer reads a diff: every file in one scroll or one file at a
/// time, unified or split.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadingChoices {
    /// One file at a time instead of every file in one scroll.
    pub single_file: bool,
    /// Side by side instead of unified.
    pub split: bool,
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

impl EventEmitter<DetailAsk> for ReviewDetail {}

impl ReviewDetail {
    /// Creates the detail region with an empty, split-mode Diff.
    ///
    /// The region never reaches the extension host: the workspace says which
    /// plugin tools exist and what is known of files not read yet, and
    /// `plugin_intents` applies what the region asks about the comparison on
    /// screen.
    pub fn new(
        tools: Arc<ComparisonTools>,
        plugin_intents: PluginIntents,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff = cx.new(|cx| {
            DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_mode(gpui_kit::component::diff::DiffMode::Unified)
        });
        let diff_subscription = cx.subscribe(&diff, |this, _, event: &DiffEvent, cx| match event {
            DiffEvent::SelectionEnded(range) => {
                this.picked = Some(LinePick {
                    path: range.path().to_string(),
                    side: side_of(range.end_side()),
                    line: range.end(),
                });
            }
            // The Kit's own chevron: what it did is what is collapsed now.
            DiffEvent::FileCollapsed(path) => {
                this.scroll.note_toggled(path, true);
                cx.notify();
            }
            DiffEvent::FileExpanded(path) => {
                this.scroll.note_toggled(path, false);
                cx.notify();
            }
            _ => {}
        });
        Self {
            scroll: ReadingScroll::new(diff.clone()),
            diff,
            choices: ReadingChoices::default(),
            room_for_split: true,
            bar_fit: Default::default(),
            narrow: None,
            follow: None,
            near_view: Vec::new(),
            tools,
            tool_choices: ToolChoices::default(),
            plugin_intents,
            file_notes: FileNotes::default(),
            comparison: None,
            observed_file: None,
            shown: None,
            positions: PositionMemory::default(),
            landing: None,
            pending: None,
            error: None,
            owner: None,
            findings: None,
            stands: finding_card::Stands::default(),
            threads: None,
            card_focus: std::collections::HashMap::new(),
            change_scroll: gpui_kit::ScrollHandle::new(),
            thread_provider: String::new(),
            reply: None,
            reply_drawn: Drawn::default(),
            reply_stage: None,
            reply_reveal: false,
            unfolded: std::collections::HashSet::new(),
            thread_note: None,
            picked: None,
            reveal: None,
            composer: None,
            composer_drawn: Drawn::default(),
            waiting: Vec::new(),
            notice: None,
            crossed: None,
            coverage: None,
            visit: None,
            collapsed_by_mark: Default::default(),
            restoring: false,
            scrolled_out: Default::default(),
            not_remarked: Default::default(),
            ends_seen: Default::default(),
            ends_carried: Default::default(),
            files_listed: false,
            history: false,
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
    pub fn has_status(&self) -> bool {
        self.pending.is_some() || self.error.is_some()
    }

    /// Whether a comparison is being prepared and none is shown yet.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the selected comparison could not be prepared.
    pub fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    /// Show the findings of the open draft, or none when no draft is open.
    pub fn set_findings(&mut self, findings: Option<Vec<Finding>>, cx: &mut Context<Self>) {
        if self.findings != findings {
            self.findings = findings;
            cx.notify();
        }
    }

    /// Say which review's draft the region holds, so the controls it draws from
    /// now on carry it. The workspace sets it where it hands the draft over, so
    /// an ask is judged by the same key it was drawn under.
    pub fn set_owner(&mut self, owner: Option<ReviewKey>) {
        self.owner = owner;
    }

    /// Show the composer that is open, or none.
    pub fn set_composer(&mut self, composer: Option<ComposerView>, cx: &mut Context<Self>) {
        // A composer that is the same one, drawn again, keeps what is known of
        // where the keyboard is.
        let same = self
            .composer
            .as_ref()
            .zip(composer.as_ref())
            .is_some_and(|(held, new)| held.input.entity_id() == new.input.entity_id());
        self.composer = composer;
        if !same {
            self.composer_drawn = Drawn::default();
        }
        cx.notify();
    }

    /// Show which places hold words that are not a finding yet.
    pub fn set_waiting(&mut self, waiting: Vec<ComposerPlace>, cx: &mut Context<Self>) {
        if self.waiting != waiting {
            self.waiting = waiting;
            cx.notify();
        }
    }

    /// Say what the last finding command said, in the bar above the diff.
    pub fn set_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        if self.notice != notice {
            self.notice = notice;
            cx.notify();
        }
    }

    /// Offer these plugin actions on every finding's card.
    pub fn set_finding_actions(
        &mut self,
        offers: Vec<finding_card::ActionOffer>,
        cx: &mut Context<Self>,
    ) {
        if *self.actions != offers {
            self.actions = std::rc::Rc::new(offers);
            cx.notify();
        }
    }

    /// Show what the history says about each finding.
    pub fn set_stands(&mut self, stands: finding_card::Stands, cx: &mut Context<Self>) {
        if self.stands != stands {
            self.stands = stands;
            cx.notify();
        }
    }

    /// Show the GitHub threads of the review, or none where it has no thread
    /// discussion.
    pub fn set_threads(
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
    pub fn thread_provider(&self) -> &str {
        &self.thread_provider
    }

    /// How many forge threads are shown on the file at `path`, for its row.
    pub fn thread_count(&self, path: &str) -> usize {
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
            self.scroll.bring_line_to_top(position, cx);
        }
        true
    }

    /// Show the reviewer's coverage, or none where there is no review to cover.
    pub fn set_coverage(&mut self, coverage: Option<CoverageView>, cx: &mut Context<Self>) {
        let restoring = self.restoring;
        if self.coverage != coverage {
            // What was seen under another mode is not evidence for this one:
            // Manual and Off keep no record of the end, and Automatic starts
            // from what is on screen now.
            if self.coverage.as_ref().map(|view| view.mode) != coverage.as_ref().map(|v| v.mode) {
                self.visit = None;
            }
            self.coverage = coverage;
            if self.reconcile_collapses(cx) && restoring {
                // The files that collapsed moved what the place was restored to.
                self.restoring = false;
                self.scroll.bring_to_top(cx);
            }
            cx.notify();
        }
    }

    /// Collapse the files that have become Reviewed and open those that have
    /// stopped being so, in one go and without handing the diff its files
    /// again. A file the reviewer opened by hand stays open until its mark
    /// changes. With coverage Off nothing is Reviewed, so nothing is collapsed.
    fn reconcile_collapses(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        let reviewed: std::collections::HashSet<FileId> = self
            .coverage
            .as_ref()
            .filter(|view| view.mode.is_shown())
            .map(|view| {
                view.marks
                    .iter()
                    .filter(|(_, mark)| mark.is_reviewed())
                    .map(|(file, _)| file.clone())
                    .collect()
            })
            .unwrap_or_default();
        let paths: Vec<(FileId, String)> = shown
            .files
            .iter()
            .map(|file| (file.file.clone(), file.path.clone()))
            .collect();
        let mut changed = false;
        for (file, path) in &paths {
            match (
                reviewed.contains(file),
                self.collapsed_by_mark.contains(file),
            ) {
                (true, false) => {
                    self.scroll.collapse(path, true, cx);
                    changed = true;
                }
                (false, true) => {
                    self.scroll.collapse(path, false, cx);
                    changed = true;
                }
                _ => {}
            }
        }
        self.collapsed_by_mark = paths
            .into_iter()
            .map(|(file, _)| file)
            .filter(|file| reviewed.contains(file))
            .collect();
        changed
    }

    fn collecting_automatically(&self) -> bool {
        self.coverage
            .as_ref()
            .is_some_and(|view| view.mode == CoverageMode::Automatic)
    }

    /// Whether the end-of-file rule is the one that leaves a file in Single
    /// file; a continuous scroll has its own, [`Self::mark_scrolled_past`].
    fn visiting(&self) -> bool {
        self.collecting_automatically() && self.layout() == Layout::Single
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
        if !visible || !self.visiting() || self.selected_file_path().as_deref() != Some(path) {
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
    pub fn carry_visit_into(&mut self, next: &Comparison) {
        // The same goes for the ends a continuous scroll has seen.
        self.ends_carried = std::mem::take(&mut self.ends_seen)
            .into_iter()
            .filter(|(file, change)| {
                next.file(file)
                    .is_some_and(|file| ChangeIdentity::of(file) == *change)
            })
            .collect();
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
    pub fn note_unmarked(&mut self, cx: &mut Context<Self>) {
        self.visit = self.visit_of_selected(false, true);
        if let Some(file) = self.selected_file_id() {
            self.not_remarked.insert(file);
        }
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
            cx.emit(DetailAsk {
                review: self.owner.clone(),
                event: DetailEvent::LeftAfterItsEnd {
                    review: visit.review,
                    file: visit.file,
                    change: visit.change,
                },
            });
        }
    }

    /// One file's coverage state, for its row; `None` while coverage is off.
    pub fn file_mark(&self, file: &FileId) -> Option<&FileMark> {
        self.coverage.as_ref()?.marks.get(file)
    }

    /// The total over the files, while coverage is shown.
    pub fn coverage_progress(&self) -> Option<&crate::coverage::Progress> {
        let view = self.coverage.as_ref().filter(|view| view.mode.is_shown())?;
        view.progress.as_ref()
    }

    /// The sent and not-yet-sent findings of one file, for its row.
    pub fn finding_ids_in_file(&self, file: &FileId) -> Vec<proofread_review::FindingId> {
        self.findings
            .as_deref()
            .map_or_else(Vec::new, |findings| per_file::ids_in_file(findings, file))
    }

    /// Mark the files whose change differs from before the last update.
    pub fn set_updated_paths(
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
    pub fn changed_in_update(&self, path: &str) -> bool {
        self.updated_paths.contains(path)
    }

    /// How many private findings are about one file, for its row.
    pub fn finding_count(&self, file: &FileId) -> usize {
        self.findings
            .as_deref()
            .map_or(0, |findings| per_file::count_in_file(findings, file))
    }

    /// The comparison on screen.
    pub fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    /// The identity of the selected file.
    pub fn selected_file_id(&self) -> Option<FileId> {
        self.selected().map(|file| file.file.clone())
    }

    /// The file the reading position is at.
    fn selected(&self) -> Option<&ShownFile> {
        self.shown.as_ref()?.files.get(self.scroll.file())
    }

    /// The file whose diff displays `path`.
    pub fn file_at_path(&self, path: &str) -> Option<FileId> {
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
    pub fn set_files_listed(&mut self, listed: bool) {
        self.files_listed = listed;
    }

    /// Say whether the files on screen are a commit's. A commit is read like a
    /// review (one scroll or one file at a time, the position following the
    /// scroll) but has no list, no coverage and no findings.
    pub fn set_history(&mut self, history: bool) {
        self.history = history;
    }

    /// Whether every file's header is a place the reading position follows:
    /// a review beside its list, or a commit.
    fn follows_scroll(&self) -> bool {
        self.files_listed || self.history
    }

    /// How the reviewer reads: the choices the workspace remembers.
    pub fn reading_choices(&self) -> ReadingChoices {
        self.choices
    }

    /// Restore the reviewer's remembered choices. It is not a change they made,
    /// so nothing is announced.
    pub fn restore_reading_choices(&mut self, choices: ReadingChoices, cx: &mut Context<Self>) {
        if self.choices != choices {
            self.choices = choices;
            cx.notify();
        }
    }

    /// Say whether the main area is wide enough for a split diff. A window too
    /// narrow shows unified and leaves the reviewer's choice as it was; the bar
    /// says which mode is drawn and what brings the two sides back.
    pub fn set_room_for_split(&mut self, room: bool) {
        self.room_for_split = room;
    }

    /// Say what the bar holds while the window has no list column, or `None`
    /// while it has one.
    pub fn set_narrow(&mut self, narrow: Option<NarrowBar>) {
        self.narrow = narrow;
    }

    /// Whether the diff is drawn side by side now.
    fn drawn_split(&self) -> bool {
        self.choices.split && self.room_for_split
    }

    /// What the bar says while Split is chosen and the window cannot draw it:
    /// the mode on screen, why the choice is not it, and what brings the two
    /// sides back. The choice itself is kept, so a wider window draws Split
    /// without the reviewer choosing again.
    fn split_note(&self) -> Option<&'static str> {
        (self.choices.split && !self.drawn_split()).then_some(
            "Split needs a wider window · showing Unified. Widen the window for both sides.",
        )
    }

    /// Switch between every file in one scroll and one file at a time, and stay
    /// on the same file and change.
    pub fn switch_files_view(&mut self, cx: &mut Context<Self>) {
        if !self.follows_scroll() {
            return;
        }
        self.choices.single_file = !self.choices.single_file;
        cx.emit(DetailAsk {
            review: self.owner.clone(),
            event: DetailEvent::ReadingChoicesChanged,
        });
        self.reveal_selected(cx);
    }

    /// Switch between unified and split, and stay on the same file and change.
    pub fn switch_diff_layout(&mut self, cx: &mut Context<Self>) {
        self.choices.split = !self.choices.split;
        cx.emit(DetailAsk {
            review: self.owner.clone(),
            event: DetailEvent::ReadingChoicesChanged,
        });
        self.reveal_selected(cx);
    }

    /// Put the keyboard in the diff itself, where lines are selected.
    pub fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.diff.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

    /// Select the first line of the change the reviewer is on and put the
    /// keyboard in the diff, so Shift+Up and Shift+Down move from there.
    ///
    /// This is how a keyboard-only reviewer reaches a line: `p` and `n` choose
    /// the change, this command selects its first line, and the diff's own keys
    /// move the selection. A file with no changed text line has none to select.
    pub fn select_current_line(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<LinePick> {
        let file = self.selected()?;
        let change = file.changes.get(self.scroll.change())?;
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
    pub fn selected_line(&self, cx: &App) -> Option<LinePick> {
        // The diff clears its selection when the files it holds change, and the
        // detail clears it when the reviewer moves to another file by a command,
        // so what it reports is a selection still on show.
        match self.diff.read(cx).selected_lines() {
            Some(range) => Some(LinePick {
                path: range.path().to_string(),
                side: side_of(range.end_side()),
                line: range.end(),
            }),
            None => self.picked.clone(),
        }
    }

    /// Forget the lines selected in the diff, with the pointer's own memory of
    /// them: a selection does not outlive the file or change it was made in.
    fn clear_line_selection(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
    }

    /// Show a finding where it belongs: the card in the pinned strip for a finding
    /// on the whole change, otherwise its file (opened when it is collapsed) and,
    /// for a line, the line.
    ///
    /// Returns whether the finding is somewhere on screen: a finding whose file
    /// left the review is nowhere.
    pub fn reveal_finding(&mut self, finding: &Finding, cx: &mut Context<Self>) -> bool {
        let Some(file) = finding.shown_file() else {
            // A comparison finding is in the strip, which holds it in view; a
            // finding whose file left the review is nowhere on screen.
            if finding.is_unmatched() {
                return false;
            }
            let at = self
                .findings
                .iter()
                .flatten()
                .filter(|held| matches!(held.shown(), Shown::Comparison))
                .position(|held| held.id() == finding.id());
            if let Some(at) = at {
                self.change_scroll.scroll_to_item(at);
            }
            cx.notify();
            return true;
        };
        let path = file.path().to_owned();
        if !self.select_file(file.file(), cx) {
            return false;
        }
        match finding.shown() {
            Shown::Line(file, line) => {
                let position = DiffLinePosition::new(
                    file.path().to_owned(),
                    diff_side(line.side()),
                    line.line(),
                );
                self.scroll.bring_line_to_top(position, cx);
            }
            _ => {
                // The card of a file finding is drawn only while the file is
                // open; opening it does not take away a Reviewed mark.
                self.scroll.collapse(&path, false, cx);
                self.scroll.bring_file_to_top(&path, cx);
            }
        }
        cx.notify();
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
        (self.plugin_intents)(
            PluginIntent::ComparisonObserved {
                comparison: comparison.clone(),
                file: None,
            },
            cx,
        );

        match ComparisonPresentation::prepare(comparison, &self.tools) {
            Ok(presentation) => self.present(comparison, presentation, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    /// Put the content `updated` now has for `file` in place: `updated` is the
    /// comparison on screen with more of that file loaded. Only that file is
    /// prepared again; the reading position, the scroll, what is collapsed and
    /// the plugin work for the comparison stay. Returns `false`, changing
    /// nothing, when `updated` is not the comparison on screen with that file,
    /// for the caller to [`Self::show`] it instead.
    pub fn fill_file(
        &mut self,
        updated: &Comparison,
        file: &FileId,
        cx: &mut Context<Self>,
    ) -> bool {
        let same = self.comparison.as_ref().is_some_and(|current| {
            current.id() == updated.id() && current.files().len() == updated.files().len()
        });
        if !same || self.pending.is_some() {
            return false;
        }
        let Some(changed) = updated.file(file) else {
            return false;
        };
        let Some(index) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.iter().position(|shown| &shown.file == file))
        else {
            return false;
        };
        let one = Comparison::new(
            updated.id().clone(),
            updated.original().clone(),
            updated.modified().clone(),
            vec![changed.clone()],
        );
        let Ok(presentation) = ComparisonPresentation::prepare(&one, &self.tools) else {
            return false;
        };
        let (Some(prepared), Some(document)) = (
            presentation.shown().into_iter().next(),
            presentation.files().into_iter().next(),
        ) else {
            return false;
        };
        let Some(shown) = self.shown.as_mut() else {
            return false;
        };
        if shown.files[index].path != prepared.path {
            return false;
        }
        let Some(read) = read_files(std::slice::from_ref(&prepared), vec![document]).pop() else {
            return false;
        };
        shown.entries[index] = FileEntry::of(changed, prepared.unsupported.is_some());
        shown.files[index] = prepared;
        self.comparison = Some(updated.clone());
        self.scroll.replace_file(index, read, cx);
        cx.notify();
        true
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
    pub fn begin_comparison(&mut self, comparison: &ComparisonId, cx: &mut Context<Self>) {
        claim_landing(&mut self.landing);
        self.reset(Leaving::Replaced(comparison), cx);
        self.pending = Some(comparison.clone());
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

    /// Show a comparison already prepared off the UI thread.
    ///
    /// The caller has already checked that this result belongs to the
    /// comparison the workspace currently shows; the detail still takes
    /// ownership of the comparison from the boundary inwards.
    pub fn show_prepared(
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
        (self.plugin_intents)(
            PluginIntent::ComparisonObserved {
                comparison: comparison.clone(),
                file: None,
            },
            cx,
        );
        self.present(comparison, presentation, cx);
    }

    /// Report that the selected comparison could not be prepared.
    pub fn show_problem(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.pending = None;
        self.reset(Leaving::Failed, cx);
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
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
        self.error = None;
        self.scroll.clear(cx);
        self.near_view.clear();
        self.collapsed_by_mark.clear();
        self.scrolled_out.clear();
        self.not_remarked.clear();
        self.ends_seen.clear();
        if matches!(why, Leaving::Cleared | Leaving::Failed) {
            self.ends_carried.clear();
        }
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
                .map(|file| {
                    let entry = match changed.get(&file.file) {
                        Some(changed) => FileEntry::of(changed, file.unsupported.is_some()),
                        None => FileEntry::path_only(file.file.clone(), file.path.clone()),
                    };
                    let (added, removed) =
                        file.changes
                            .iter()
                            .fold((0, 0), |(added, removed), change| {
                                (
                                    added + change.modified().len(),
                                    removed + change.original().len(),
                                )
                            });
                    entry.with_lines(added, removed)
                })
                .collect()
        };
        self.scroll.load(read_files(&shown, presentation.files()));
        self.collapsed_by_mark.clear();
        // What a review update left identical keeps what was seen of its end.
        for (file, change) in std::mem::take(&mut self.ends_carried) {
            if let Some(shown) = shown.iter().find(|shown| shown.file == file) {
                self.scroll.mark_ended(&shown.path);
                self.ends_seen.insert(file, change);
            }
        }
        self.shown = Some(ShownComparison {
            files: shown,
            entries,
        });
        // The Reviewed files are collapsed before the diff is first handed its
        // files, so the place the reviewer lands on is where they read.
        self.reconcile_collapses(cx);
        // The one-shot landing intent belongs to this presentation and is
        // consumed by it, whether or not it names a file this comparison has.
        let landing = self
            .landing
            .take()
            .map(|landing| landing.position)
            .or_else(|| self.positions.recall(comparison.id()).cloned());
        match landing {
            Some(position) => {
                self.apply_position(&position);
                self.reveal_selected(cx);
            }
            None => self.sync_diff(cx),
        }
        // The host receives the comparison and the explicitly selected file:
        // it never chooses a different file on its own.
        self.observe_current_file(cx);
        // The same comparison shown again keeps a visit to the file that is
        // still on show; any other presentation ends it.
        self.settle_visit(Leaving::Selection, cx);
        self.restoring = true;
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
        self.scroll.select(index, change, position.header);
        found
    }

    /// Reveal the selected file, at its selected change when it has one.
    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.selected() else {
            return;
        };
        if !self.scroll.at_header() && file.changes.get(self.scroll.change()).is_some() {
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
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

    /// Detach the review the region was reading, before another one is
    /// attached.
    ///
    /// Everything the review owned is dropped together: the draft's findings,
    /// where they stand and the actions plugins offer on them; the threads and
    /// the reply; the open composer, the places holding words that are not a
    /// finding, and what the last finding command said; the coverage and the
    /// file filter. The comparison itself is reset, and with it the line
    /// selection, the notes about unread files and the landing intent.
    ///
    /// What is the reviewer's rather than a review's stays: the reading choices
    /// and the remembered position of every comparison, so returning to the
    /// review lands where it was left. The visit is settled here, once, so the
    /// next comparison's presentation cannot judge a file of the review that
    /// was left.
    pub fn detach(&mut self, cx: &mut Context<Self>) {
        self.settle_visit(Leaving::Cleared, cx);
        self.visit = None;
        self.findings = None;
        self.stands = finding_card::Stands::default();
        self.actions = std::rc::Rc::new(Vec::new());
        self.threads = None;
        self.thread_provider = String::new();
        self.reply = None;
        self.reply_drawn = Drawn::default();
        self.reply_stage = None;
        self.reply_reveal = false;
        self.unfolded.clear();
        self.thread_note = None;
        self.composer = None;
        self.composer_drawn = Drawn::default();
        self.waiting.clear();
        self.notice = None;
        self.coverage = None;
        self.listed = None;
        self.updated_paths.clear();
        // A line the old comparison was about to bring on screen belongs to it,
        // not to whatever is attached next.
        self.reveal = None;
        self.pending = None;
        self.landing = None;
        self.reset(Leaving::Cleared, cx);
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

    /// Tell the workspace which comparison and explicit file the detail is
    /// showing, so the plugin work it asks for describes them.
    fn observe_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        let Some(file) = self.selected_file_id() else {
            return;
        };
        if self.observed_file.as_ref() == Some(&file) {
            return;
        }
        self.observed_file = Some(file.clone());
        (self.plugin_intents)(
            PluginIntent::ComparisonObserved {
                comparison,
                file: Some(file),
            },
            cx,
        );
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
        let Some(next) = self.listed_neighbour(self.scroll.file(), true) else {
            return;
        };
        self.scroll.select(next, 0, true);
        self.reveal_file(cx);
    }

    /// Reveal one changed file selected by its stable identity.
    ///
    /// Group navigation resolves a file by identity, so a reference to a file
    /// this comparison no longer contains is refused rather than clamped to
    /// whichever file now sits at that position. Returns whether the file is
    /// part of the displayed comparison.
    pub fn select_file(&mut self, file: &FileId, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.iter().position(|held| &held.file == file))
        else {
            return false;
        };
        self.scroll.select(index, 0, true);
        self.clear_line_selection(cx);
        self.reveal_file(cx);
        true
    }

    /// The changed files of the displayed comparison, in order, each with the
    /// kind of change it is.
    pub fn file_entries(&self) -> &[FileEntry] {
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
    pub fn set_listed_files(
        &mut self,
        listed: Option<(ComparisonId, std::collections::BTreeSet<FileId>)>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.listed = listed;
        cx.notify();
        let selected = self.scroll.file();
        self.shown.as_ref()?;
        if self.is_listed(selected) {
            return None;
        }
        let first = (0..self.shown.as_ref()?.files.len()).find(|index| self.is_listed(*index))?;
        self.scroll.select(first, 0, true);
        let path = self.shown.as_ref()?.files[first].path.clone();
        self.clear_line_selection(cx);
        self.reveal_file(cx);
        Some(path)
    }

    /// Whether the file filter lists the file: true while none is applied.
    pub fn lists_file(&self, file: &FileId) -> bool {
        self.listed
            .as_ref()
            .is_none_or(|(_, keep)| keep.contains(file))
    }

    /// The position of the selected file among [`Self::file_entries`].
    pub fn selected_file_index(&self) -> Option<usize> {
        self.shown.as_ref().map(|_| self.scroll.file())
    }

    /// The display path of the file the region currently selects.
    /// What the shown comparison changed, or `None` when none is shown.
    pub fn change_totals(&self) -> Option<ChangeTotals> {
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

    /// The path of the file the reading position is at.
    pub fn selected_file_path(&self) -> Option<String> {
        self.selected().map(|file| file.path.clone())
    }

    /// Where the region currently is, or `None` when no comparison is shown.
    pub fn position(&self) -> Option<DetailPosition> {
        let file = self.selected();
        self.shown.as_ref()?;
        Some(DetailPosition {
            file: file.map(|held| held.file.clone()),
            path: file.map(|held| held.path.clone()),
            change: self.scroll.change(),
            header: self.scroll.at_header(),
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
        if self.shown.is_none() {
            return;
        }
        self.scroll.select(first, 0, true);
        self.reveal_file(cx);
    }

    /// Reveal the last file's first change.
    pub fn show_last_file(&mut self, cx: &mut Context<Self>) {
        let count = self.shown.as_ref().map_or(0, |shown| shown.files.len());
        let last = (0..count)
            .rev()
            .find(|index| self.is_listed(*index))
            .unwrap_or_else(|| count.saturating_sub(1));
        if self.shown.is_none() {
            return;
        }
        self.scroll.select(last, 0, true);
        self.reveal_file(cx);
    }

    /// Reveal the previous file's first change.
    pub fn show_previous_file(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.listed_neighbour(self.scroll.file(), false) else {
            return;
        };
        self.scroll.select(previous, 0, true);
        self.reveal_file(cx);
    }

    fn step_change(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.shown.is_none() {
            return;
        }
        let selected_file = self.scroll.file();
        // Crossing into another file stays among the listed files.
        let before = self.listed_neighbour(selected_file, false);
        let after = self.listed_neighbour(selected_file, true);
        let count = self.scroll.changes_in(selected_file);
        let target = self.scroll.change() as isize + delta;
        let mut crossed = None;
        if (0..count as isize).contains(&target) {
            self.scroll.select(selected_file, target as usize, false);
        } else if target < 0 {
            let Some(before) = before else {
                self.crossed = Some(Crossing::BeforeFirst);
                cx.notify();
                return;
            };
            let count = self.scroll.changes_in(before);
            self.scroll.select(before, count.saturating_sub(1), false);
            crossed = Some(Crossing::Previous);
        } else {
            let Some(after) = after else {
                self.crossed = Some(Crossing::PastLast);
                cx.notify();
                return;
            };
            self.scroll.select(after, 0, false);
            crossed = Some(Crossing::Next);
        }
        self.crossed = crossed;
        self.clear_line_selection(cx);
        // Stepping to a change is reading it: its file opens.
        self.scroll.open_current(cx);
        self.reveal_change(cx);
    }

    fn reveal_file(&mut self, cx: &mut Context<Self>) {
        self.restoring = false;
        self.settle_visit(Leaving::Selection, cx);
        self.crossed = None;
        // Whatever line was selected was selected in the file being left.
        self.clear_line_selection(cx);
        self.sync_diff(cx);
        self.scroll.bring_to_top(cx);
        self.observe_current_file(cx);
        cx.notify();
    }

    /// Hand the Diff what the pane must show: every file in Continuous, the
    /// selected file alone in Single file; and draw it unified or split.
    ///
    /// It changes nothing while the Diff already holds it, so stepping through
    /// one file's changes keeps its scrolling. A new set of files starts at the
    /// top, and [`ReadingScroll`] puts the reviewer's place back.
    fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let layout = self.layout();
        self.scroll.show(layout, cx);
        let split = self.drawn_split();
        self.scroll.set_split(split, cx);
    }

    /// How the files are held: every file in one scroll, or one at a time where
    /// the file list is the navigator and the reviewer chose it.
    fn layout(&self) -> Layout {
        if self.follows_scroll() && self.choices.single_file {
            Layout::Single
        } else {
            Layout::Continuous
        }
    }

    fn reveal_change(&mut self, cx: &mut Context<Self>) {
        self.restoring = false;
        self.settle_visit(Leaving::Selection, cx);
        self.sync_diff(cx);
        self.scroll.bring_to_top(cx);
        // Moving to another file is an explicit artifact selection too.
        self.observe_current_file(cx);
        cx.notify();
    }

    fn nav_state(&self) -> Option<NavState> {
        let shown = self.shown.as_ref()?;
        Some(NavState {
            file: self.scroll.file() + 1,
            file_count: shown.files.len(),
            change: self.scroll.change() + 1,
            change_count: self.scroll.changes_in(self.scroll.file()),
        })
    }

    /// The bar above the diff: where the reviewer is, and how the diff is read.
    ///
    /// Where the file list is the navigator it carries the review's totals and
    /// the two switches; elsewhere it also carries the file picker and the file
    /// steps, because no list is beside the diff. The change indicator is here
    /// as well as in each file's header, because a header scrolls away.
    fn render_bar(
        &self,
        nav: NavState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let finding_menu = self
            .findings
            .is_some()
            .then(|| Self::render_finding_menu(cx.entity(), self.owner.clone()));
        let narrow_controls = self
            .narrow
            .as_ref()
            .map(|bar| self.render_narrow_controls(bar, &nav, cx))
            .unwrap_or_default();
        let follow_control = self.render_follow_control(cx);
        let tool_controls = self.render_comparison_tools(cx);
        let fit = self.bar_fit.frame(window.rem_size(), self.follows_scroll());
        let compact = fit.compact();
        let view_menu = (compact && self.narrow.is_none()).then(|| self.render_view_menu(cx));
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let has_previous_file = nav.file > 1;
        let has_next_file = nav.file < nav.file_count;
        let has_previous_change = nav.change > 1 || nav.file > 1;
        let has_next_change = nav.change < nav.change_count || nav.file < nav.file_count;
        let file_label = format!("File {} of {}", nav.file, nav.file_count);
        let selected = self.selected();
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
        let listed = self.files_listed;
        let narrow = self.narrow.as_ref();
        let totals = self.change_totals().filter(|_| listed && narrow.is_none());
        // Too narrow for the switches: they go into the View menu, so the row
        // stays one row. The path takes what room is left and is cut in the
        // middle rather than pushing a control onto a second row; the row only
        // wraps where even that does not fit.
        let path_slot = div().flex().flex_1().min_w_0().children(
            selected
                .filter(|_| narrow.is_none())
                .map(|file| Self::render_selected_path(&file.path, "proofread-selected-path", cx)),
        );
        let path_slot = if narrow.is_none() {
            fit.path_slot(path_slot)
        } else {
            path_slot
        };
        let row = div()
            .flex_shrink_0()
            .min_h_9()
            .px_2()
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .text_size(proofread_theme::SMALL)
            .text_color(muted)
            .children((!listed).then(|| {
                // The file picker is the way to any file by name where no list
                // is beside the diff.
                Button::new("proofread-files-open")
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .label("Files…")
                    .accessibility_label("Go to file…")
                    .tooltip_with_action(
                        "Go to a changed file by name",
                        &GoToFile,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(GoToFile.boxed_clone(), cx);
                    })
            }))
            .children((!listed).then(|| {
                nav_button(
                    "proofread-previous-file",
                    IconName::ChevronLeft,
                    "Previous file",
                    &ShowPreviousFile,
                    has_previous_file,
                    cx.listener(|this, _, _, cx| this.show_previous_file(cx)),
                )
            }))
            .children((!listed).then(|| {
                nav_button(
                    "proofread-next-file",
                    IconName::ChevronRight,
                    "Next file",
                    &ShowNextFile,
                    has_next_file,
                    cx.listener(|this, _, _, cx| this.show_next_file(cx)),
                )
            }))
            .children(narrow_controls)
            .children(totals.map(|totals| {
                div()
                    .id("proofread-diff-totals")
                    .role(Role::Group)
                    .test_support()
                    .aria_label(totals.sentence())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(theme.success)
                            .child(format!("+{}", totals.added)),
                    )
                    .child(
                        div()
                            .text_color(theme.danger)
                            .child(format!("\u{2212}{}", totals.removed)),
                    )
                    .child(format!(
                        "{} file{}",
                        totals.files,
                        if totals.files == 1 { "" } else { "s" }
                    ))
            }))
            .children(narrow.is_none().then(|| {
                div()
                    .id("proofread-file-indicator")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(file_label.clone())
                    .child(file_label)
            }))
            // Which file the reading position is at, where a header that has
            // scrolled away cannot say it.
            .child(path_slot)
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
                &ShowPreviousChange,
                has_previous_change,
                cx.listener(|this, _, _, cx| this.show_previous_change(cx)),
            ))
            .child(nav_button(
                "proofread-next-change",
                IconName::ChevronDown,
                "Next change",
                &ShowNextChange,
                has_next_change,
                cx.listener(|this, _, _, cx| this.show_next_change(cx)),
            ))
            .children(finding_menu)
            .children(follow_control.filter(|_| narrow.is_none()))
            .children(narrow.is_none().then(|| {
                fit.switches(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .children(view_menu)
                        .children((self.follows_scroll() && !compact).then(|| {
                            self.render_switch(
                                SwitchSpec {
                                    id: "proofread-files-view",
                                    name: "How files are shown",
                                    action: &SwitchFilesView,
                                    first: ("proofread-files-view-continuous", "Continuous"),
                                    second: ("proofread-files-view-single", "Single file"),
                                    second_chosen: self.choices.single_file,
                                    tooltip: "Every file in one scroll, or one file at a time",
                                },
                                std::rc::Rc::new(cx.listener(|this, single: &bool, _, cx| {
                                    this.choose_files_view(*single, cx)
                                })),
                                theme,
                                cx,
                            )
                        }))
                        .children((!compact).then(|| {
                            self.render_switch(
                                SwitchSpec {
                                    id: "proofread-diff-layout",
                                    name: "Diff layout",
                                    action: &SwitchDiffLayout,
                                    first: ("proofread-diff-layout-unified", "Unified"),
                                    second: ("proofread-diff-layout-split", "Split"),
                                    second_chosen: self.choices.split,
                                    // The pointer learns what the switch will
                                    // do before it is pressed, as the View
                                    // menu's own entry words it.
                                    tooltip: if self.room_for_split {
                                        "One column, or the two sides side by side"
                                    } else {
                                        "Split needs a wider window: Unified is shown until there is room"
                                    },
                                },
                                std::rc::Rc::new(cx.listener(|this, split: &bool, _, cx| {
                                    this.choose_diff_layout(*split, cx)
                                })),
                                theme,
                                cx,
                            )
                        })),
                )
            }))
            // Which tool shows the changes, where more than one is offered.
            .children(tool_controls);
        let row = if narrow.is_none() {
            fit.observe(row)
        } else {
            row
        };
        let row = row.id("proofread-detail-caption-row");
        div()
            .id("proofread-detail-caption")
            .test_support()
            .flex_shrink_0()
            .flex()
            .flex_col()
            // The bar sits on the boards' panel surface, a step off the diff.
            .bg(proofread_theme::look(cx).panel)
            .border_b_1()
            .border_color(theme.border)
            .child(row)
            // What the last finding command said, in the bar and not in a strip
            // of its own.
            .children(self.notice.clone().map(|notice| {
                div()
                    .id("proofread-finding-notice")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(notice.clone())
                    .px_3()
                    .pb_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(notice)
            }))
            // What the last thread command said, the same way.
            .children(self.thread_note.clone().map(|note| {
                div()
                    .id("proofread-thread-notice")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(note.clone())
                    .px_3()
                    .pb_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(note)
            }))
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
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.foreground)
                    .child(note)
            }))
            // Which mode is actually on screen while the reviewer's Split is
            // held back for the window's width: said here, under the switch
            // that shows the choice, so the two never seem to disagree.
            .children(self.split_note().map(|note| {
                div()
                    .id("proofread-diff-layout-note")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(note)
                    .px_3()
                    .pb_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(note)
            }))
    }
}

/// What a switch does when one of its two choices is pressed: the choice is
/// `true` for the second.
type Chosen = std::rc::Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// One of the two switches of the bar: two choices, the chosen one marked, and
/// the key that flips it in its name and tooltip.
struct SwitchSpec {
    id: &'static str,
    name: &'static str,
    action: &'static dyn gpui_kit::Action,
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
    second_chosen: bool,
    tooltip: &'static str,
}

impl ReviewDetail {
    fn render_switch(
        &self,
        spec: SwitchSpec,
        choose: Chosen,
        theme: &gpui_kit::component::Theme,
        cx: &App,
    ) -> impl IntoElement {
        let option = |(id, label): (&'static str, &'static str), second: bool| {
            crate::chosen::option(
                Toggle::new(id).label(label),
                spec.second_chosen == second,
                theme,
            )
        };
        // The boards draw no key cap beside a switch: its key is in its name
        // for assistive technology and in its tooltip.
        let name = match proofread_keys::bound_key(spec.action, cx) {
            Some(key) => format!(
                "{} · Key: {}",
                spec.name,
                gpui_kit::component::kbd::Kbd::format(&key)
            ),
            None => spec.name.to_owned(),
        };
        let first = option(spec.first, false);
        let second = option(spec.second, true);
        crate::chosen::keeps_keyboard(div().id(spec.id))
            .role(Role::Group)
            .test_support()
            .aria_label(name)
            .flex_shrink_0()
            .flex()
            .items_center()
            .child(
                ToggleGroup::new((spec.id, 1usize))
                    .segmented()
                    .single()
                    .outline()
                    .small()
                    .child(first)
                    .child(second)
                    .on_click(move |checks, window, cx| {
                        if let Some(option) = crate::chosen::pressed(checks) {
                            choose(&(option == 1), window, cx);
                        }
                    }),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(spec.tooltip)
                    .action(spec.action, Some(DETAIL_KEY_CONTEXT))
                    .build(window, cx)
            })
    }

    /// Show every file in one scroll, or one at a time, and stay on the same
    /// file and change.
    fn choose_files_view(&mut self, single_file: bool, cx: &mut Context<Self>) {
        if self.choices.single_file != single_file {
            self.switch_files_view(cx);
        }
    }

    /// Draw the diff split or unified, and stay on the same file and change.
    fn choose_diff_layout(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.choices.split != split {
            self.switch_diff_layout(cx);
        }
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

impl ReviewDetail {
    /// The bar's View menu, where the two switches go when the bar has no room
    /// for them: each choice is an item, the chosen one checked.
    fn render_view_menu(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let detail = cx.entity();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let room = self.room_for_split;
        let continuous_scroll = self.follows_scroll();
        // The name says what is chosen, as the switches' checked buttons do.
        let mut name = String::from("View");
        if continuous_scroll {
            name.push_str(if single {
                " · Single file"
            } else {
                " · Continuous"
            });
        }
        name.push_str(if split { " · Split" } else { " · Unified" });
        let tooltip = if continuous_scroll {
            "How files are shown and the diff layout"
        } else {
            "The diff layout"
        };
        Button::new("proofread-diff-view-menu")
            .small()
            .ghost()
            .flex_shrink_0()
            .label("View")
            .dropdown_caret(true)
            .accessibility_label(name)
            .tooltip(tooltip)
            .dropdown_menu(move |menu, _, cx| {
                let heading = |name: &str, action: &dyn gpui_kit::Action| match key_text(action, cx)
                {
                    Some(key) => format!("{name} · {key}"),
                    None => name.to_owned(),
                };
                let choose_files = |single_file: bool| {
                    let detail = detail.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |detail, cx| detail.choose_files_view(single_file, cx));
                    }
                };
                let choose_layout = |split: bool| {
                    let detail = detail.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |detail, cx| detail.choose_diff_layout(split, cx));
                    }
                };
                let mut menu = menu;
                if continuous_scroll {
                    menu = menu
                        .label(heading("How files are shown", &SwitchFilesView))
                        .item(
                            PopupMenuItem::new("Continuous")
                                .checked(!single)
                                .on_click(choose_files(false)),
                        )
                        .item(
                            PopupMenuItem::new("Single file")
                                .checked(single)
                                .on_click(choose_files(true)),
                        )
                        .separator();
                }
                menu.label(heading("Diff layout", &SwitchDiffLayout))
                    .item(
                        PopupMenuItem::new("Unified")
                            .checked(!split)
                            .on_click(choose_layout(false)),
                    )
                    .item(
                        PopupMenuItem::new(if room {
                            "Split"
                        } else {
                            "Split, when the window is wider"
                        })
                        .checked(split)
                        .on_click(choose_layout(true)),
                    )
            })
            .into_any_element()
    }
}

/// One compact icon button with an accessible name and tooltip.
fn nav_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    action: &'static dyn gpui_kit::Action,
    enabled: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .icon(Icon::new(icon))
        .small()
        .ghost()
        .accessibility_label(label)
        .tooltip_with_action(label, action, Some(DETAIL_KEY_CONTEXT))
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
                    .text_base()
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
                    .text_base()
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
                    .text_base()
                    .text_color(theme.muted_foreground)
                    .child("This comparison has no changed files."),
            );
        }
        root = root.child(self.render_bar(nav, window, cx));
        // The findings on the whole change are pinned here, above the diff, and
        // so is the composer that writes one.
        let whole_change = self.render_whole_change(cx);
        root = root.children(whole_change);
        // Each file's header in the scroll says what kind of change it is and,
        // for a file with no text, why: said once, at the file, and never in a
        // band or a row above the diff.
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
                .child(self.render_diff(window, cx))
                .child({
                    let detail = cx.entity();
                    self.scroll.sentinels().frame_end(move |window, cx| {
                        detail.update(cx, |detail, cx| detail.settled(window, cx))
                    })
                })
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

/// What a card's controls ask in the name of `owner`, the review whose drawing
/// made the card.
fn edit_handler(detail: &Entity<ReviewDetail>, owner: Option<ReviewKey>) -> FindingHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let (id, owner) = (id.clone(), owner.clone());
        detail.update(cx, |_, cx| {
            cx.emit(DetailAsk {
                review: owner,
                event: DetailEvent::Edit(id),
            })
        });
    })
}

fn remove_handler(detail: &Entity<ReviewDetail>, owner: Option<ReviewKey>) -> FindingHandler {
    let detail = detail.clone();
    std::rc::Rc::new(move |id, _, cx| {
        let (id, owner) = (id.clone(), owner.clone());
        detail.update(cx, |_, cx| {
            cx.emit(DetailAsk {
                review: owner,
                event: DetailEvent::Remove(id),
            })
        });
    })
}

fn card_handlers(
    detail: &Entity<ReviewDetail>,
    owner: Option<ReviewKey>,
    stands: finding_card::Stands,
    offers: std::rc::Rc<Vec<finding_card::ActionOffer>>,
) -> CardHandlers {
    let emit = |event: fn(FindingId) -> DetailEvent| {
        let detail = detail.clone();
        let owner = owner.clone();
        let handler: FindingHandler = std::rc::Rc::new(move |id, _, cx| {
            let (id, owner) = (id.clone(), owner.clone());
            detail.update(cx, |_, cx| {
                cx.emit(DetailAsk {
                    review: owner,
                    event: event(id),
                })
            });
        });
        handler
    };
    CardHandlers {
        edit: edit_handler(detail, owner.clone()),
        remove: remove_handler(detail, owner.clone()),
        place: emit(DetailEvent::PlaceUnmatched),
        keep: emit(DetailEvent::KeepUnmatched),
        stands,
        offers,
        run: {
            let detail = detail.clone();
            std::rc::Rc::new(move |id, key, _, cx| {
                let (id, key, owner) = (id.clone(), key.to_owned(), owner.clone());
                detail.update(cx, |_, cx| {
                    cx.emit(DetailAsk {
                        review: owner,
                        event: DetailEvent::RunAction(id, key),
                    })
                });
            })
        },
        key_context: DETAIL_KEY_CONTEXT,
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

/// The prefix of the identity of a marker that says a draft is waiting.
const DRAFT_WAITING: &str = "proofread-draft-waiting/";

/// Whether a marker's identity says that words are waiting on its line.
fn marker_is_a_draft(id: &ElementId) -> bool {
    matches!(id, ElementId::Name(name) if name.starts_with(DRAFT_WAITING))
}

/// The prefix of the identity of a marker that only reports where it is.
const ANCHOR: &str = "proofread-anchor/";

/// How far apart, in lines, the reporting markers of a file are at least, and
/// how many a very long file gets at most.
const ANCHOR_EVERY: usize = 8;
const ANCHORS_PER_FILE: usize = 400;

/// The path a reporting marker's identity names, when it is one.
fn anchor_path(id: &ElementId) -> Option<String> {
    match id {
        ElementId::Name(name) => name
            .strip_prefix(ANCHOR)
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, path)| path.to_owned()),
        _ => None,
    }
}

/// What the room under the last file says it is.
const END_OF_THE_REVIEW: &str = "End of the review";
const END_OF_THE_COMMIT: &str = "End of the commit";

/// The changed lines each change starts at, as the diff names them: where a
/// change is brought to the top.
fn change_start(path: &str, change: &proofread_review::ChangedLines) -> Option<DiffLinePosition> {
    // A pure insertion has no original line and a pure deletion no modified
    // line; the start is whichever side the change actually touches.
    if !change.modified().is_empty() {
        Some(DiffLinePosition::new(
            path.to_owned(),
            DiffSide::Modified,
            change.modified().start(),
        ))
    } else if !change.original().is_empty() {
        Some(DiffLinePosition::new(
            path.to_owned(),
            DiffSide::Original,
            change.original().start(),
        ))
    } else {
        None
    }
}

/// The files of a presentation as the reading position holds them: each with
/// its document, where its changes start and where it ends.
fn read_files(shown: &[ShownFile], documents: Vec<DiffFile>) -> Vec<ReadFile> {
    shown
        .iter()
        .zip(documents)
        .map(|(file, document)| ReadFile {
            path: file.path.clone(),
            document,
            has_text: file.unsupported.is_none(),
            changes: file
                .changes
                .iter()
                .map(|change| change_start(&file.path, change))
                .collect(),
        })
        .collect()
}

/// What a file's header says, gathered before the diff paints it.
#[derive(Clone)]
struct HeaderInfo {
    /// The path the file had before, for a rename.
    old_path: Option<String>,
    /// What kind of change it is, when the diff cannot say so itself, said in
    /// full as the file list says it.
    kind: Option<String>,
    /// Why there is no text diff, when there is none.
    reason: Option<String>,
    /// What a header can add about a change with no text.
    note: Option<String>,
    /// The kind of change in few words.
    brief: String,
    /// How many changes the file has, and which one the reviewer is on (the file
    /// the reading position is at) or would land on.
    changes: usize,
    current: usize,
    /// What happened to reading its content, when it is being read or could not
    /// be.
    reading: Option<String>,
    /// The file to ask for again, when its read failed and can be retried.
    retry: Option<FileId>,
    /// What coverage says of the file, while coverage is shown.
    coverage: Option<HeaderCoverage>,
    /// Whether words for a finding on the whole file are waiting, with no
    /// composer open on them.
    draft_waiting: bool,
    /// How many findings the file holds, said on its header while the file is
    /// collapsed: its cards are folded away with it.
    findings: usize,
    /// How many forge threads the file holds, said the same way.
    threads: usize,
    collapsed: bool,
}

/// What a file's header says of its coverage.
#[derive(Clone)]
struct HeaderCoverage {
    mark: FileMark,
    /// What leaving the file will do under the automatic rule, while it is the
    /// file the keys act on.
    rule: Option<&'static str>,
    /// Whether the reviewer unreviewed this change, so analyzers will not mark it.
    held: bool,
    /// What the reviewer was last told about this file.
    notice: Option<String>,
    first_unreviewed: Option<FileId>,
}

/// One file's header in the diff: its path, what kind of change it is, its
/// counts, and its position among its own changes with previous and next. The
/// header is not sticky, and the Kit keeps its own control at its start.
fn file_header(
    file: &DiffFile,
    info: Option<&HeaderInfo>,
    sentinels: &scroll::Sentinels,
    detail: &Entity<ReviewDetail>,
    owner: Option<ReviewKey>,
    cx: &mut App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    let path = file.path().to_string();
    let name = match info.and_then(|info| info.old_path.as_deref()) {
        Some(old) => format!("{old} \u{2192} {path}"),
        None => path.clone(),
    };
    let counts =
        file.additions() + file.deletions() > 0 || info.is_none_or(|info| info.changes > 0);
    let note = info.and_then(|info| info.note.clone());
    let mut header = div()
        .relative()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(sentinels.header_sentinel(&path))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_2()
                .gap_y_1()
                .child(
                    div()
                        .id(format!("proofread-file-path/{path}"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(name.clone())
                        .min_w_0()
                        .truncate()
                        .font_medium()
                        .child(name),
                )
                .children(info.filter(|info| info.kind.is_some()).map(|info| {
                    div()
                        .id(format!("proofread-file-banner/{path}"))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(info.kind.clone().unwrap_or_default())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(info.brief.clone())
                }))
                .children(info.filter(|info| info.draft_waiting).map(|_| {
                    div()
                        .id(format!("proofread-file-draft-waiting/{path}"))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(format!("A draft finding is waiting on {path}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.primary)
                        .child(Icon::new(IconName::CircleDot).size_3())
                        .child("Draft finding waiting")
                }))
                .children(
                    info.filter(|info| info.collapsed && info.findings > 0)
                        .map(|info| {
                            let words = match info.findings {
                                1 => "1 finding".to_owned(),
                                count => format!("{count} findings"),
                            };
                            div()
                                .id(format!("proofread-file-findings/{path}"))
                                .role(Role::Status)
                                .test_support()
                                .aria_label(format!("{words} in this file, folded away with it"))
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.foreground)
                                .child(words)
                        }),
                )
                .children(
                    info.filter(|info| info.collapsed && info.threads > 0)
                        .map(|info| {
                            let words = match info.threads {
                                1 => "1 thread".to_owned(),
                                count => format!("{count} threads"),
                            };
                            div()
                                .id(format!("proofread-file-threads/{path}"))
                                .role(Role::Status)
                                .test_support()
                                .aria_label(format!("{words} in this file, folded away with it"))
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.foreground)
                                .child(words)
                        }),
                )
                .children(counts.then(|| {
                    div()
                        .id(format!("proofread-file-counts/{path}"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format!(
                            "{} lines added, {} removed",
                            file.additions(),
                            file.deletions()
                        ))
                        .flex()
                        .gap_1()
                        .text_size(proofread_theme::SMALL)
                        .child(
                            div()
                                .text_color(theme.success)
                                .child(format!("+{}", file.additions())),
                        )
                        .child(
                            div()
                                .text_color(theme.danger)
                                .child(format!("\u{2212}{}", file.deletions())),
                        )
                }))
                .child(
                    div()
                        .id(format!("proofread-header-note/{path}"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(note.clone().unwrap_or_default())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .children(note),
                )
                .child(div().flex_1())
                .children(
                    info.filter(|info| info.changes > 0)
                        .map(|info| change_controls(&path, info, detail)),
                )
                .children(
                    info.and_then(|info| info.coverage.as_ref())
                        .map(|coverage| {
                            reviewed_control(&path, coverage, detail, owner.clone(), cx)
                        }),
                ),
        );
    if let Some(coverage) = info.and_then(|info| info.coverage.as_ref()) {
        header = header.children(coverage_notes(&path, coverage, detail, owner.clone(), cx));
    }
    if let Some(info) = info {
        if let Some(reason) = &info.reason {
            header = header.child(
                div()
                    .id(format!("proofread-no-text-diff/{path}"))
                    .role(Role::Status)
                    .test_support()
                    .aria_label(reason.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(reason.clone()),
            );
        }
        if let Some(reading) = &info.reading {
            header = header.child(
                div()
                    .id(format!("proofread-file-reading/{path}"))
                    .role(Role::Status)
                    .test_support()
                    .aria_label(reading.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.foreground)
                    .child(reading.clone()),
            );
        }
        if let Some(file) = info.retry.clone() {
            let detail = detail.clone();
            let owner = owner.clone();
            header = header.child(
                div().child(
                    Button::new(ElementId::Name(
                        format!("proofread-file-retry/{path}").into(),
                    ))
                    .xsmall()
                    .outline()
                    .label("Retry")
                    .accessibility_label(format!("Read {path} again"))
                    .on_click(move |_, _, cx| {
                        let (file, owner) = (file.clone(), owner.clone());
                        detail.update(cx, |_, cx| {
                            cx.emit(DetailAsk {
                                review: owner,
                                event: DetailEvent::RetryRead(file),
                            })
                        });
                    }),
                ),
            );
        }
    }
    header.into_any_element()
}

/// Who marked a file Reviewed, or why it is open for another look, in a few
/// words the header can carry.
fn mark_words(mark: &FileMark) -> Option<String> {
    match mark {
        FileMark::Unreviewed => None,
        FileMark::Reviewed {
            automatic: true, ..
        } => Some("Reviewed automatically".to_owned()),
        FileMark::Reviewed {
            plugin: Some(title),
            ..
        } => Some(format!("Reviewed by {title}")),
        FileMark::Reviewed { .. } => Some("Reviewed by you".to_owned()),
        FileMark::Earlier { why, .. } => Some(format!("Needs another look: {}", why.phrase())),
    }
}

/// The Reviewed control of a file's header, with who marked it. Marking and
/// unmarking are the keys `r` and `u`, acting on this file.
fn reviewed_control(
    path: &str,
    coverage: &HeaderCoverage,
    detail: &Entity<ReviewDetail>,
    owner: Option<ReviewKey>,
    cx: &App,
) -> impl IntoElement {
    let reviewed = coverage.mark.is_reviewed();
    let handler = {
        let detail = detail.clone();
        let path = path.to_owned();
        move |checked: &bool, _: &mut Window, cx: &mut App| {
            let (path, reviewed, owner) = (path.clone(), *checked, owner.clone());
            detail.update(cx, |_, cx| {
                cx.emit(DetailAsk {
                    review: owner,
                    event: DetailEvent::ChooseReviewed { path, reviewed },
                });
            });
        }
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(proofread_theme::SMALL)
        // Muted: the header offers a mark, it does not ask every file for one.
        .text_color(cx.theme().muted_foreground)
        .children(mark_words(&coverage.mark).map(|words| {
            div()
                .id(format!("proofread-file-mark/{path}"))
                .role(Role::Status)
                .test_support()
                .aria_label(coverage.mark.describe())
                .child(words)
        }))
        .child(
            Checkbox::new(format!("proofread-file-reviewed/{path}"))
                .label("Reviewed")
                .checked(reviewed)
                .tooltip(if reviewed {
                    "Remove the Reviewed mark from this file \u{b7} press u"
                } else {
                    "Mark this file Reviewed and go to the next file that is not \u{b7} press r"
                })
                .on_click(handler),
        )
}

/// What a header says under its first line about the file's coverage: the
/// automatic rule, a hold against analyzers, and what the reviewer was told.
fn coverage_notes(
    path: &str,
    coverage: &HeaderCoverage,
    detail: &Entity<ReviewDetail>,
    owner: Option<ReviewKey>,
    cx: &App,
) -> Vec<gpui_kit::AnyElement> {
    let theme = cx.theme();
    let mut notes = Vec::new();
    if let Some(rule) = coverage.rule {
        notes.push(
            div()
                .id("proofread-coverage-rule")
                .role(Role::Status)
                .test_support()
                .aria_label(rule)
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(rule)
                .into_any_element(),
        );
    }
    if coverage.held {
        let words = "You unreviewed this; analyzers will not mark it";
        let detail = detail.clone();
        let path = path.to_owned();
        let owner = owner.clone();
        notes.push(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(proofread_theme::SMALL)
                .child(
                    div()
                        .id("proofread-coverage-hold")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(format!("{words}. Allow lets them mark it again."))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(theme.foreground)
                        .child(Icon::new(IconName::Ban).size_3())
                        .child(format!("{words} \u{b7}")),
                )
                .child(
                    Button::new("proofread-allow-analyzers")
                        .small()
                        .ghost()
                        .label("Allow")
                        .accessibility_label("Allow analyzers to mark this file reviewed again")
                        .tooltip(
                            "Let a later analyzer run mark this file again. Marking it \
                             yourself with r also ends this",
                        )
                        .on_click(move |_, _, cx| {
                            let (path, owner) = (path.clone(), owner.clone());
                            detail.update(cx, |detail, cx| {
                                detail.allow_analyzers_on(owner, &path, cx)
                            });
                        }),
                )
                .into_any_element(),
        );
    }
    if let Some(notice) = &coverage.notice {
        notes.push(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .id("proofread-coverage-notice")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(notice.clone())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.foreground)
                        .child(notice.clone()),
                )
                .children(coverage.first_unreviewed.clone().map(|first| {
                    let reader = detail.clone();
                    Button::new("proofread-first-unreviewed")
                        .xsmall()
                        .outline()
                        .label("Go to first unreviewed file")
                        .on_click(move |_, _, cx| {
                            reader.update(cx, |detail, cx| detail.select_file(&first, cx));
                        })
                }))
                .into_any_element(),
        );
    }
    notes
}

/// "Change N of M" with the buttons that step to the previous and next change.
fn change_controls(
    path: &str,
    info: &HeaderInfo,
    detail: &Entity<ReviewDetail>,
) -> impl IntoElement {
    let label = format!("Change {} of {}", info.current + 1, info.changes);
    let step = |id: &'static str,
                icon: IconName,
                name: &'static str,
                action: &'static dyn gpui_kit::Action,
                delta: isize| {
        let detail = detail.clone();
        let path = path.to_owned();
        Button::new(ElementId::Name(format!("{id}/{path}").into()))
            .icon(Icon::new(icon))
            .small()
            .ghost()
            .accessibility_label(format!("{name} in {path}"))
            .tooltip_with_action(name, action, Some(DETAIL_KEY_CONTEXT))
            .on_click(move |_, _, cx| {
                let path = path.clone();
                detail.update(cx, |detail, cx| detail.step_in_file(&path, delta, cx));
            })
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(proofread_theme::SMALL)
        .child(
            div()
                .id(format!("proofread-file-change/{path}"))
                .role(Role::Status)
                .test_support()
                .aria_label(label.clone())
                .child(label),
        )
        .child(step(
            "proofread-file-previous-change",
            IconName::ChevronUp,
            "Previous change",
            &ShowPreviousChange,
            -1,
        ))
        .child(step(
            "proofread-file-next-change",
            IconName::ChevronDown,
            "Next change",
            &ShowNextChange,
            1,
        ))
}

impl ReviewDetail {
    /// The diff, with the private findings drawn at their lines.
    ///
    /// A line finding is shown beneath the line it was written on, in the
    /// side's own numbering; the diff's own add control writes a new one.
    fn render_diff(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A reviewer at laptop width must be able to read a whole changed line:
        // each half of a side-by-side diff is about 500 px there, so a long line
        // wraps onto further rows (one numbered line, drawn over several rows)
        // instead of being cut off at the edge with nothing to say it goes on.
        // A change with no text still needs its meaning in the diff's own file
        // header: a mode change would otherwise read "+0 −0" and nothing more.
        let headers = std::rc::Rc::new(self.header_infos());
        let sentinels = self.scroll.sentinels();
        let anchors = sentinels.clone();
        // The diff keeps one marker for a line, the first it is given: what the
        // reviewer is doing comes before what orients them.
        let mut markers: Vec<DiffGutterMarker> = self.cursor_marker(cx).into_iter().collect();
        markers.extend(self.waiting_markers());
        markers.extend(self.current_change_markers());
        markers.extend(self.anchor_markers());
        let cursor_sentinels = sentinels.clone();
        let header_detail = cx.entity();
        // The review whose drawing every control in this diff belongs to: a
        // card, a line's add control, a header's mark or Allow. It is read now,
        // while the frame that draws them is made, and carried with each ask;
        // reading it when a click arrives would name whatever review is there
        // by then.
        let owner = self.owner.clone();
        let header_owner = owner.clone();
        // The header of the file at the top stays pinned over the diff, with
        // its file's controls, so what is being read is always named. The
        // Kit lands a line below it, not under it.
        let diff = Diff::new(&self.diff)
            .soft_wrap(true)
            .sticky_header(true)
            .render_header(move |file, _, cx| {
                file_header(
                    file,
                    headers.get(file.path().as_ref()),
                    &sentinels,
                    &header_detail,
                    header_owner.clone(),
                    cx,
                )
            })
            .gutter_markers(markers)
            .render_gutter_marker(move |marker, _, cx| {
                if let Some(path) = anchor_path(marker.id()) {
                    return div()
                        .relative()
                        .size_full()
                        .child(anchors.anchor_sentinel(&path))
                        .into_any_element();
                }
                if marker.id() == &ElementId::Name(selection::CURSOR.into()) {
                    return div()
                        .id("proofread-selected-line")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(marker.label().clone())
                        .relative()
                        .size_full()
                        .child(cursor_sentinels.cursor_sentinel())
                        .into_any_element();
                }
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
                    .child(
                        Icon::new(if marker_is_a_draft(marker.id()) {
                            IconName::CircleDot
                        } else {
                            IconName::ChevronRight
                        })
                        .size_3(),
                    )
                    .into_any_element()
            });
        let cards_here: Vec<Finding> = self
            .findings
            .iter()
            .flatten()
            .filter(|finding| {
                matches!(
                    finding.shown(),
                    Shown::Line(..) | Shown::File(..) | Shown::Unmatched(Some(..))
                )
            })
            .cloned()
            .collect();
        let mut annotations: Vec<DiffAnnotation> = self.finding_annotations();
        let shown_threads = self.threads_in_the_diff();
        annotations.extend(self.thread_annotations(&shown_threads));
        // Where the one file on screen ends, said under its last line: the
        // end of its diff is a thing a reviewer can see and, by its label, a
        // check can find.
        // A collapsed file has no last line on show: its end is not drawn, and
        // the room under the last file hangs on that file's header instead.
        let mut ends = self.ends_of_diff();
        ends.retain(|(path, _)| !self.scroll.is_collapsed(path));
        let last_file = self.scroll.files().last().map(|file| file.path.clone());
        let space = (self.layout() == Layout::Continuous && self.follows_scroll())
            .then(|| scroll::room_for_last_file(window));
        annotations.extend(ends.iter().map(|(path, position)| {
            DiffAnnotation::line(scroll::end_marker_id(path), position.clone())
        }));
        // The last file of a continuous scroll may have no last line to hang the
        // end of the review on (it has no text): it is hung on its header.
        let spaced_on_header = space.is_some()
            && last_file
                .as_ref()
                .is_some_and(|path| !ends.iter().any(|(end, _)| end == path));
        // The composer sits under its line, or under its file's header. The one
        // for the whole change is in the strip above the diff.
        let composing = self.composer.clone();
        match composing.as_ref().map(|view| &view.site) {
            Some(Site::Line(pick)) => annotations.push(DiffAnnotation::line(
                ElementId::Name(composer::COMPOSER_ID.into()),
                DiffLinePosition::new(pick.path.clone(), diff_side(pick.side), pick.line),
            )),
            Some(Site::File(path)) => annotations.push(DiffAnnotation::file(
                ElementId::Name(composer::COMPOSER_ID.into()),
                path.clone(),
            )),
            _ => {}
        }
        // Hung last on the header, under the file's cards and its composer: the
        // room is the end of the review, and nothing of the file comes after it.
        if spaced_on_header && let Some(path) = &last_file {
            annotations.push(DiffAnnotation::file(
                scroll::end_marker_id(path),
                path.clone(),
            ));
        }
        let composer_handlers = self.composer_handlers(&cx.entity());
        let composer_sentinels = self.scroll.sentinels();
        let end_words = if self.history {
            END_OF_THE_COMMIT
        } else {
            END_OF_THE_REVIEW
        };
        let end_sentinels = self.scroll.sentinels();
        let detail = cx.entity();
        let adding = detail.clone();
        let adding_owner = owner.clone();
        let focusing = detail.clone();
        let cards = std::rc::Rc::new(cards_here);
        let thread_cards = std::rc::Rc::new(shown_threads);
        let thread_cards_in_diff = threads::InDiff {
            detail: detail.clone(),
            handlers: threads::handlers(&detail, owner.clone()),
            reply: self.reply.clone(),
            unfolded: self.unfolded.clone(),
            sentinels: self.scroll.sentinels(),
        };
        let handlers = card_handlers(
            &detail,
            owner.clone(),
            self.stands.clone(),
            self.actions.clone(),
        );
        let diff =
            diff.annotations(annotations)
                .render_annotation(move |annotation, window, cx| {
                    if annotation.id() == &ElementId::Name(composer::COMPOSER_ID.into())
                        && let Some(view) = &composing
                    {
                        return composer::render(
                            view,
                            &composer_handlers,
                            composer_sentinels.composer_sentinel(),
                            cx,
                        );
                    }
                    if let Some(path) = scroll::end_path(annotation.id()) {
                        let room = (last_file.as_deref() == Some(path.as_str()))
                            .then_some(space)
                            .flatten()
                            .map(|height| (height, end_words));
                        let sentinel = end_sentinels.end_sentinel(&path);
                        return if spaced_on_header && last_file.as_deref() == Some(path.as_str()) {
                            scroll::review_end(room, cx)
                        } else {
                            scroll::end_marker(path, sentinel, room, cx)
                        };
                    }
                    if let Some(shown) = thread_cards
                        .iter()
                        .find(|shown| &threads::card_id(shown.thread.id()) == annotation.id())
                    {
                        return thread_cards_in_diff.render(shown, window, cx);
                    }
                    let found = cards
                        .iter()
                        .find(|finding| &finding_card::card_id(finding.id()) == annotation.id());
                    match found {
                        Some(finding) => {
                            let focus = cards::finding_focus(&focusing, finding.id(), window, cx);
                            div()
                                .id(ElementId::Name(
                                    format!("proofread-finding-focus/{}", finding.id().as_str())
                                        .into(),
                                ))
                                .track_focus(&focus)
                                .child(finding_card::render(finding, Frame::InDiff, &handlers, cx))
                                .into_any_element()
                        }
                        None => div().into_any_element(),
                    }
                });
        if self.findings.is_none() {
            return diff;
        }
        // A click on a line's code chooses the line, as a click on its number
        // does, so `c` writes where the reviewer pointed. The Kit keeps a drag
        // for itself: it selects text.
        let choosing = detail.clone();
        let diff = diff.on_line_click(move |position, click, _, cx| {
            let position = position.clone();
            let words = click.click_count() > 1;
            choosing.update(cx, |this, cx| this.click_line(position, words, cx));
        });
        diff.on_add_annotation(move |range, _, cx| {
            let pick = LinePick {
                path: range.path().to_string(),
                side: side_of(range.end_side()),
                line: range.end(),
            };
            let owner = adding_owner.clone();
            adding.update(cx, |_, cx| {
                cx.emit(DetailAsk {
                    review: owner,
                    event: DetailEvent::WriteOnLine(Some(pick)),
                })
            });
        })
    }

    /// The last source line of each file the diff holds, with its path, where
    /// the file list is the navigator: the places the files end.
    fn ends_of_diff(&self) -> Vec<(String, DiffLinePosition)> {
        if !self.follows_scroll() {
            return Vec::new();
        }
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let held: Vec<&ShownFile> = match self.layout() {
            Layout::Continuous => shown.files.iter().collect(),
            Layout::Single => self.selected().into_iter().collect(),
        };
        held.into_iter()
            .filter(|file| file.unsupported.is_none())
            .filter_map(|file| {
                let (side, line) = file.last_line?;
                Some((
                    file.path.clone(),
                    DiffLinePosition::new(file.path.clone(), diff_side(side), line),
                ))
            })
            .collect()
    }

    /// The last source line of the selected file's diff and the path it is in,
    /// where the file list is the navigator.
    fn end_of_diff(&self) -> Option<(String, DiffLinePosition)> {
        let path = self.selected_file_path()?;
        self.ends_of_diff()
            .into_iter()
            .find(|(end, _)| *end == path)
    }

    /// What every file's header says, by path.
    fn header_infos(&self) -> std::collections::HashMap<String, HeaderInfo> {
        let Some(shown) = self.shown.as_ref() else {
            return Default::default();
        };
        let selected = self.scroll.file();
        let file_note = |file: &FileId| -> Option<&FileNote> {
            let comparison = self.comparison.as_ref()?;
            self.file_notes
                .get(&(comparison.id().clone(), file.clone()))
        };
        let reading = |file: &FileId| -> Option<String> {
            match file_note(file)? {
                FileNote::Problem(problem) | FileNote::Failed(problem) => Some(problem.clone()),
                FileNote::BeingRead => Some("Reading this file\u{2026}".to_owned()),
            }
        };
        shown
            .files
            .iter()
            .zip(&shown.entries)
            .enumerate()
            .map(|(index, (file, entry))| {
                let note = entry.change().header_note().map(str::to_owned);
                let info = HeaderInfo {
                    old_path: entry.old_path().map(str::to_owned),
                    kind: (!entry.change().is_plain()).then(|| entry.label()),
                    reason: entry.change().reason().map(str::to_owned),
                    note,
                    brief: entry.change().brief().to_owned(),
                    changes: file.changes.len(),
                    current: if index == selected {
                        self.scroll.change()
                    } else {
                        0
                    },
                    reading: file
                        .unsupported
                        .is_some()
                        .then(|| reading(&file.file))
                        .flatten(),
                    retry: (file.unsupported.is_some()
                        && matches!(file_note(&file.file), Some(FileNote::Failed(_))))
                    .then(|| file.file.clone()),
                    coverage: self.header_coverage(index, file),
                    findings: self.findings_in(&file.path),
                    threads: self.thread_count(&file.path),
                    collapsed: self.scroll.is_collapsed(&file.path),
                    draft_waiting: self.waiting_on(&ComposerPlace::File {
                        path: file.path.clone(),
                    }) && !self
                        .composer
                        .as_ref()
                        .is_some_and(|view| view.site == Site::File(file.path.clone())),
                };
                (file.path.clone(), info)
            })
            .collect()
    }

    /// What coverage says of the file at `index`, while coverage is shown.
    fn header_coverage(&self, index: usize, file: &ShownFile) -> Option<HeaderCoverage> {
        let view = self.coverage.as_ref().filter(|view| view.mode.is_shown())?;
        let mark = view.marks.get(&file.file)?.clone();
        let selected = index == self.scroll.file();
        let notice = view
            .notice
            .as_ref()
            .filter(|_| selected)
            .and_then(|notice| notice.for_file(&file.file));
        Some(HeaderCoverage {
            rule: (selected && view.mode == CoverageMode::Automatic && !mark.is_reviewed())
                .then(|| self.automatic_rule_note())
                .flatten(),
            held: view.held.contains(&file.file) && !mark.is_reviewed(),
            notice: notice.map(|(message, _)| message.to_owned()),
            first_unreviewed: notice
                .and_then(|(_, first)| first)
                .filter(|id| {
                    self.lists_file(id)
                        && view.marks.get(id).is_some_and(|mark| !mark.is_reviewed())
                })
                .cloned(),
            mark,
        })
    }

    /// The paint of one frame is complete: the file at the top, the ends that
    /// were seen and the files near the view are now known.
    fn settled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_none() {
            return;
        }
        let settled = self.scroll.settle();
        self.keep_composer_focus(settled.composer.is_some(), window, cx);
        self.keep_reply_focus(settled.reply.is_some(), window, cx);
        self.reveal_reply(settled.reply, cx);
        if self.reveal.is_some() {
            // A composer is taller than its line: what has to be on screen is
            // the composer.
            let seen = if matches!(
                self.composer.as_ref().map(|view| &view.site),
                Some(Site::Line(_))
            ) {
                settled.composer
            } else {
                settled.cursor
            };
            self.settle_reveal(seen, cx);
        }
        for (path, visible) in &settled.ends {
            if *visible {
                self.note_end_seen(path);
            }
            self.end_painted(path, *visible, cx);
        }
        if self.collecting_automatically()
            && self.files_listed
            && let Some(top) = settled.top
        {
            self.mark_scrolled_past(top, cx);
        }
        let near: Vec<FileId> = match self.layout() {
            Layout::Single => self.selected_file_id().into_iter().collect(),
            Layout::Continuous => {
                let shown = self.shown.as_ref();
                settled
                    .near
                    .iter()
                    .filter_map(|index| shown.and_then(|shown| shown.files.get(*index)))
                    .map(|file| file.file.clone())
                    .collect()
            }
        };
        if near != self.near_view {
            self.near_view = near;
            cx.notify();
        }
        // Where a list is beside the diff the reading position follows the file
        // at the top, so the list says where the scroll is. A commit's files
        // have no list to keep in step.
        if self.follows_scroll()
            && let Some(top) = settled.scrolled_to
        {
            self.follow_scroll(top, cx);
        }
    }

    /// The end of the file at `path` is on screen: remember which change that
    /// was the end of.
    fn note_end_seen(&mut self, path: &str) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(file) = shown.files.iter().find(|file| file.path == path) else {
            return;
        };
        let Some(change) = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.file(&file.file).map(ChangeIdentity::of))
        else {
            return;
        };
        self.ends_seen.insert(file.file.clone(), change);
    }

    /// Automatic coverage in a continuous scroll: a file is marked once its end
    /// has been on screen and its last line has scrolled out of the top of the
    /// view, which is when another file is at the top. Each file is judged once
    /// as it goes past; one passed over without its end ever on screen, as by a
    /// jump, is left alone, and one the reviewer unreviewed is not marked again
    /// by the same pass. A file back at the top is judged afresh when it leaves.
    fn mark_scrolled_past(&mut self, top: usize, cx: &mut Context<Self>) {
        let (Some(shown), Some(comparison), Some(review)) = (
            self.shown.as_ref(),
            self.comparison.as_ref(),
            self.coverage.as_ref().and_then(|view| view.review.clone()),
        ) else {
            return;
        };
        let mut marks = Vec::new();
        let mut at_or_below = Vec::new();
        for (index, file) in shown.files.iter().enumerate() {
            if index >= top {
                at_or_below.push(file.file.clone());
                continue;
            }
            if self.scrolled_out.contains(&file.file) {
                continue;
            }
            self.scrolled_out.insert(file.file.clone());
            if !self.scroll.end_seen(&file.path) {
                continue;
            }
            if self.not_remarked.remove(&file.file) {
                continue;
            }
            if let Some(changed) = comparison.file(&file.file) {
                marks.push((file.file.clone(), ChangeIdentity::of(changed)));
            }
        }
        for file in at_or_below {
            self.scrolled_out.remove(&file);
        }
        for (file, change) in marks {
            cx.emit(DetailAsk {
                review: self.owner.clone(),
                event: DetailEvent::LeftAfterItsEnd {
                    review: review.clone(),
                    file,
                    change,
                },
            });
        }
    }

    /// The reviewer scrolled until another file is at the top: the reading
    /// position follows it, and so does the file list's selection.
    fn follow_scroll(&mut self, top: usize, cx: &mut Context<Self>) {
        if self.shown.is_none() || top == self.scroll.file() {
            return;
        }
        self.scroll.select(top, 0, true);
        self.settle_visit(Leaving::Selection, cx);
        self.crossed = None;
        self.observe_current_file(cx);
        cx.notify();
    }

    /// Whether a control drawn while the region held `owner` may act on what
    /// the region holds now.
    ///
    /// A frame can be drawn for one review and clicked after the region has
    /// been handed another's draft and comparison: the keys collide, so the
    /// region must refuse what its own reading position would move for before
    /// it changes anything. The workspace judges the ask it is given the same
    /// way; this keeps the change the region makes on the way there from
    /// landing in the review now on screen.
    fn drawn_for(&self, owner: Option<&ReviewKey>) -> bool {
        self.owner.as_ref() == owner
    }

    /// Make the file at `path` the one the coverage keys act on, without moving
    /// the scroll: a header's own control was used.
    pub fn choose_for_command(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(index) = self.scroll.index_of(path) else {
            return;
        };
        if index != self.scroll.file() {
            self.scroll.select(index, 0, true);
            self.clear_line_selection(cx);
            self.observe_current_file(cx);
            cx.notify();
        }
    }

    /// A header's Allow control: let analyzers mark that file again.
    ///
    /// The control names the review whose frame drew it. When the region holds
    /// another review now, choosing the file and telling the host what is shown
    /// would both act on the wrong review before the workspace could refuse the
    /// ask, so nothing is done for it. The compare is by key, the same identity
    /// the workspace answers with.
    fn allow_analyzers_on(&mut self, owner: Option<ReviewKey>, path: &str, cx: &mut Context<Self>) {
        if !self.drawn_for(owner.as_ref()) {
            return;
        }
        self.choose_for_command(path, cx);
        if let Some(file) = self.selected_file_id() {
            cx.emit(DetailAsk {
                review: owner,
                event: DetailEvent::AllowAnalyzers(file),
            });
        }
    }

    /// Step to the next or previous change from a file's own header.
    fn step_in_file(&mut self, path: &str, delta: isize, cx: &mut Context<Self>) {
        let Some(index) = self.scroll.index_of(path) else {
            return;
        };
        if index != self.scroll.file() {
            self.scroll.select(index, 0, true);
            self.clear_line_selection(cx);
        }
        self.step_change(delta, cx);
    }

    /// The files whose content is read when it comes near the view: the one the
    /// reviewer is at, and, in a continuous scroll, the files painted and the
    /// one after them.
    pub fn files_near_the_view(&self) -> Vec<FileId> {
        let mut files: Vec<FileId> = self.selected_file_id().into_iter().collect();
        for file in &self.near_view {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
        files
    }

    /// Markers on lines of every file of a continuous scroll, painted as
    /// nothing, which report where they are: with them a scroll inside a long
    /// file still says which file is at the top.
    fn anchor_markers(&self) -> Vec<DiffGutterMarker> {
        if !self.follows_scroll() || self.layout() != Layout::Continuous {
            return Vec::new();
        }
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let mut markers = Vec::new();
        for file in &shown.files {
            let Some((side, last)) = file.last_line else {
                continue;
            };
            let step = (last / ANCHORS_PER_FILE).max(ANCHOR_EVERY);
            for line in (1..=last).step_by(step) {
                markers.push(DiffGutterMarker::new(
                    ElementId::Name(format!("{ANCHOR}{line}/{}", file.path).into()),
                    DiffLinePosition::new(file.path.clone(), diff_side(side), line),
                ));
            }
        }
        markers
    }

    /// A marker beside each line that holds words which are not a finding yet,
    /// except the one a composer is open at: it shows them itself.
    fn waiting_markers(&self) -> Vec<DiffGutterMarker> {
        let open = self.composer.as_ref().and_then(|view| match &view.site {
            Site::Line(pick) => Some(pick.clone()),
            _ => None,
        });
        self.waiting
            .iter()
            .filter_map(|place| match place {
                ComposerPlace::Line { path, side, line } => {
                    let here = LinePick {
                        path: path.clone(),
                        side: *side,
                        line: *line,
                    };
                    (open.as_ref() != Some(&here)).then(|| {
                        let side_word = finding_words::side_word(*side);
                        DiffGutterMarker::new(
                            ElementId::Name(
                                format!("{DRAFT_WAITING}{path}/{side_word}/{line}").into(),
                            ),
                            DiffLinePosition::new(path.clone(), diff_side(*side), *line),
                        )
                        .with_label(format!(
                            "A draft finding is waiting on line {line} of {path} ({side_word} side)"
                        ))
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// A marker beside each line of the change the reviewer is on, on whichever
    /// sides it touches.
    fn current_change_markers(&self) -> Vec<DiffGutterMarker> {
        let Some(file) = self.selected() else {
            return Vec::new();
        };
        let Some(change) = file.changes.get(self.scroll.change()) else {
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

    /// What leaving the selected file will do under the automatic rule.
    fn automatic_rule_note(&self) -> Option<&'static str> {
        let file = self.selected_file_id()?;
        let path = self.selected_file_path()?;
        if self.end_of_diff().is_none() {
            return Some("No diff end: mark it");
        }
        if self.layout() == Layout::Continuous {
            return Some(if self.not_remarked.contains(&file) {
                "Unmarked: not re-marked"
            } else if self.scroll.end_seen(&path) {
                "End shown: marks on leaving"
            } else {
                "End not shown yet"
            });
        }
        let visit = self.visit.as_ref().filter(|visit| visit.file == file);
        Some(match visit {
            Some(visit) if visit.unmarked => "Unmarked: not re-marked",
            Some(visit) if visit.end_shown => "End shown: marks on leaving",
            _ => "End not shown yet",
        })
    }

    /// The findings on the whole change and the composer that writes one, pinned
    /// above the diff. It is nothing at all while there is neither.
    fn render_whole_change(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let cards: Vec<&Finding> = self
            .findings
            .iter()
            .flatten()
            .filter(|finding| matches!(finding.shown(), Shown::Comparison))
            .collect();
        let composing = self
            .composer
            .as_ref()
            .filter(|composer| composer.site == Site::Change);
        let waiting = composing.is_none() && self.waiting_on(&ComposerPlace::Change);
        if cards.is_empty() && composing.is_none() && !waiting {
            return None;
        }
        let theme = cx.theme();
        let detail = cx.entity();
        let handlers = card_handlers(
            &detail,
            self.owner.clone(),
            self.stands.clone(),
            self.actions.clone(),
        );
        let composer = composing.map(|view| {
            composer::render(
                view,
                &self.composer_handlers(&detail),
                self.scroll.sentinels().composer_sentinel(),
                cx,
            )
        });
        let waiting_row = waiting.then(|| {
            let detail = detail.clone();
            let owner = self.owner.clone();
            div()
                .id("proofread-whole-change-waiting")
                .role(Role::Status)
                .test_support()
                .aria_label("A draft finding on the whole change is waiting")
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child("A draft finding on the whole change is waiting")
                .child(
                    Button::new("proofread-whole-change-continue")
                        .small()
                        .ghost()
                        .label("Continue")
                        .accessibility_label("Continue the draft finding on the whole change")
                        .on_click(move |_: &ClickEvent, _, cx| {
                            let owner = owner.clone();
                            detail.update(cx, |_, cx| {
                                cx.emit(DetailAsk {
                                    review: owner,
                                    event: DetailEvent::WriteOnComparison,
                                })
                            });
                        }),
                )
        });
        let mut list = div()
            .id("proofread-whole-change-list")
            .flex()
            .flex_col()
            .max_h(rems(24.))
            .overflow_y_scroll()
            .track_scroll(&self.change_scroll);
        for finding in cards {
            list = list.child(finding_card::render(finding, Frame::Pinned, &handlers, cx));
        }
        let list = list
            .children(waiting_row)
            .children(composer.map(|composer| div().px_3().py_2().child(composer)));
        Some(
            div()
                .id("proofread-whole-change")
                .role(Role::Group)
                .test_support()
                .aria_label("Findings on the whole change")
                .flex_shrink_0()
                .relative()
                .max_h(rems(24.))
                .border_b_1()
                .border_color(theme.border)
                .child(list)
                .vertical_scrollbar(&self.change_scroll)
                .into_any_element(),
        )
    }

    /// Whether words that are not a finding yet are kept for `place`.
    fn waiting_on(&self, place: &ComposerPlace) -> bool {
        self.waiting.contains(place)
    }

    /// What the open composer's controls ask the workspace for.
    fn composer_handlers(&self, detail: &Entity<ReviewDetail>) -> composer::Handlers {
        let owner = self.owner.clone();
        let emit = |event: DetailEvent| {
            let (detail, owner) = (detail.clone(), owner.clone());
            move |cx: &mut App| {
                let (owner, event) = (owner.clone(), event.clone());
                detail.update(cx, |_, cx| {
                    cx.emit(DetailAsk {
                        review: owner,
                        event,
                    })
                })
            }
        };
        let (save, discard, close) = (
            emit(DetailEvent::ComposerSave),
            emit(DetailEvent::ComposerDiscard),
            emit(DetailEvent::ComposerClose),
        );
        let scope = detail.clone();
        let scope_owner = owner;
        composer::Handlers {
            scope: std::rc::Rc::new(move |chosen, _, cx| {
                let owner = scope_owner.clone();
                scope.update(cx, |_, cx| {
                    cx.emit(DetailAsk {
                        review: owner,
                        event: DetailEvent::ComposerScope(chosen),
                    })
                })
            }),
            save: std::rc::Rc::new(move |_, cx| save(cx)),
            discard: std::rc::Rc::new(move |_, cx| discard(cx)),
            close: std::rc::Rc::new(move |_, cx| close(cx)),
        }
    }

    /// The Finding menu of the bar: a finding on the selected line, the file or
    /// the whole change.
    fn render_finding_menu(detail: Entity<Self>, owner: Option<ReviewKey>) -> impl IntoElement {
        Button::new("proofread-finding-menu")
            .small()
            .outline()
            .flex_shrink_0()
            .icon(Icon::new(IconName::Plus))
            .dropdown_caret(true)
            .label("Finding")
            .accessibility_label("Finding")
            .tooltip(
                "Write a finding on the selected line (c), the file (Shift+C) or the whole change",
            )
            .dropdown_menu(move |menu, _, _| {
                [
                    ("On the selected line…", DetailEvent::WriteOnLine(None)),
                    ("On the file…", DetailEvent::WriteOnFile),
                    ("On the whole change…", DetailEvent::WriteOnComparison),
                ]
                .into_iter()
                .fold(menu, |menu, (label, event)| {
                    let detail = detail.clone();
                    let owner = owner.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let (owner, event) = (owner.clone(), event.clone());
                        detail.update(cx, |_, cx| {
                            cx.emit(DetailAsk {
                                review: owner,
                                event,
                            })
                        });
                    }))
                })
            })
    }

    /// The summary of the selected file when the text comparison cannot show it.
    fn selected_no_text_summary(&self) -> Option<String> {
        // A file with no text is a header in a continuous scroll, with its
        // sentence under it. Alone, it has no diff, so the sentence stands in
        // its place.
        let file = self.selected()?;
        let alone = self.layout() == Layout::Single;
        file.unsupported.clone().filter(|_| alone)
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
            .text_base()
            .text_color(theme.muted_foreground)
            .child(div().text_color(theme.foreground).child(summary))
            .child(format!(
                "There is no text diff for this file. {} next file · {} previous file · {} go to a file",
                key_text(&ShowNextFile, cx).unwrap_or_default(),
                key_text(&ShowPreviousFile, cx).unwrap_or_default(),
                key_text(&GoToFile, cx).unwrap_or_default(),
            ))
            .children(self.no_text_coverage(cx))
            .children(self.notice_cards(cx))
            .children(self.notice_threads(cx))
    }

    /// Alone, a file with no text has no header in the diff: its Reviewed
    /// control, who marked it and what the reviewer was told stand under the
    /// sentence that takes the diff's place.
    fn no_text_coverage(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let shown = self.shown.as_ref()?;
        let index = self.scroll.file();
        let file = shown.files.get(index)?;
        let coverage = self.header_coverage(index, file)?;
        let detail = cx.entity();
        let owner = self.owner.clone();
        let notes = coverage_notes(&file.path, &coverage, &detail, owner.clone(), cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(reviewed_control(&file.path, &coverage, &detail, owner, cx))
                .children(notes)
                .into_any_element(),
        )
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
            header: false,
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
            lines: Arc::from(Vec::new()),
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
            header: false,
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
            header: false,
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
            header: false,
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
            header: false,
        };
        assert_eq!(resolve_position(&files, &beyond), Some((1, 3, true)));
        // A file with no changed group has no change to land on.
        let empty = vec![file("a.rs", 0)];
        let named = DetailPosition {
            file: Some(empty[0].file.clone()),
            path: None,
            change: 3,
            header: false,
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
    /// A region showing the sample's first comparison, with the asks it emits
    /// collected and the plugin intents it makes counted: what a control reached
    /// after the region moved on can be judged by.
    struct Drawn {
        detail: Entity<ReviewDetail>,
        intents: std::rc::Rc<std::cell::Cell<usize>>,
        asks: std::rc::Rc<std::cell::RefCell<Vec<DetailAsk>>>,
        _subscription: Subscription,
    }

    fn drawn_sample(cx: &mut gpui_kit::TestAppContext) -> Drawn {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        let review = proofread_sample::SampleReview::new();
        let comparison = review.commits()[0].comparison().clone();
        let tools =
            Arc::new(ComparisonTools::new().with(proofread_text_diff::TextComparisonTool::new()));
        let intents = Rc::new(Cell::new(0));
        let counted = intents.clone();
        let plugin_intents: PluginIntents = Rc::new(move |_, _| counted.set(counted.get() + 1));
        let asks: Rc<RefCell<Vec<DetailAsk>>> = Rc::default();
        let detail = cx.update(|cx| cx.new(|cx| ReviewDetail::new(tools, plugin_intents, cx)));
        let seen = asks.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(&detail, move |_, event: &DetailAsk, _| {
                seen.borrow_mut().push(event.clone())
            })
        });
        cx.update(|cx| detail.update(cx, |detail, cx| detail.show(&comparison, cx)));
        Drawn {
            detail,
            intents,
            asks,
            _subscription: subscription,
        }
    }

    /// The paths of the first two files of what the region shows.
    fn two_paths(
        cx: &mut gpui_kit::TestAppContext,
        detail: &Entity<ReviewDetail>,
    ) -> (String, String) {
        cx.update(|cx| {
            let detail = detail.read(cx);
            let shown = detail
                .shown
                .as_ref()
                .expect("the sample comparison is shown");
            assert!(
                shown.files.len() >= 2,
                "the sample comparison changes more than one file"
            );
            (shown.files[0].path.clone(), shown.files[1].path.clone())
        })
    }

    /// Two reviews whose drafts name the same paths and thread ids.
    fn two_reviews() -> (
        proofread_review_id::ReviewKey,
        proofread_review_id::ReviewKey,
    ) {
        (
            proofread_review_id::branch_draft_key("repo", "refs/heads/main", "refs/heads/topic"),
            proofread_review_id::branch_draft_key("repo", "refs/heads/main", "refs/heads/other"),
        )
    }

    /// A header's Allow control drawn for A reaches the region after it has been
    /// handed B: it must not move B's reading position or tell the host that a
    /// file of B's is shown, and the same control drawn for B still acts.
    #[gpui_kit::test]
    fn a_stale_allow_changes_neither_the_position_nor_what_the_host_is_told(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let drawn = drawn_sample(cx);
        let (detail, intents, asks) = (&drawn.detail, &drawn.intents, &drawn.asks);
        let (first, second) = two_paths(cx, detail);
        let (a, b) = two_reviews();

        // A's frame is what is on screen, and the reading position is A's.
        cx.update(|cx| {
            detail.update(cx, |detail, cx| {
                detail.set_owner(Some(a.clone()));
                detail.choose_for_command(&first, cx);
            })
        });
        let intents_before = intents.get();

        // B is handed over before the frame that draws B: the region holds B's
        // draft and comparison now, while the control reached is A's.
        cx.update(|cx| {
            detail.update(cx, |detail, cx| {
                detail.set_owner(Some(b.clone()));
                let before = detail.selected_file_id();
                detail.allow_analyzers_on(Some(a.clone()), &second, cx);
                assert_eq!(
                    detail.selected_file_id(),
                    before,
                    "B's reading position did not move"
                );
            })
        });
        let at = cx.update(|cx| {
            let detail = detail.read(cx);
            let shown = detail.shown.as_ref().expect("the comparison is shown");
            shown.files[detail.scroll.file()].path.clone()
        });
        assert_eq!(
            at, first,
            "and it is still A's first file of the comparison"
        );
        assert_eq!(
            intents.get(),
            intents_before,
            "the host was not told a file of B's is shown"
        );
        assert!(asks.borrow().is_empty(), "and nothing was asked about B");

        // The same control drawn for B asks in B's name and moves to its file.
        cx.update(|cx| {
            detail.update(cx, |detail, cx| {
                detail.set_owner(Some(b.clone()));
                detail.allow_analyzers_on(Some(b.clone()), &second, cx);
            })
        });
        let (path, file) = cx.update(|cx| {
            let detail = detail.read(cx);
            let shown = detail.shown.as_ref().expect("the comparison is shown");
            let file = shown.files[detail.scroll.file()].clone();
            (file.path.clone(), file.file.clone())
        });
        assert_eq!(path, second, "B's Allow chose B's file");
        let asked = asks.borrow();
        assert_eq!(asked.len(), 1, "one ask, in B's name");
        assert_eq!(asked[0].review, Some(b));
        assert!(
            matches!(&asked[0].event, DetailEvent::AllowAnalyzers(given) if given == &file),
            "{:?} names the file B now shows",
            asked[0].event
        );
    }

    /// A thread card's controls are made where the card is drawn, for the review
    /// whose frame draws it: after B is handed over, A's card still asks in A's
    /// name, and a fold of A's card does not fold B's thread of the same id.
    #[gpui_kit::test]
    fn a_thread_card_drawn_for_another_review_asks_and_folds_in_its_own_name(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use proofread_review_discussion::ThreadId;

        let drawn = drawn_sample(cx);
        let (detail, asks) = (&drawn.detail, &drawn.asks);
        let (a, b) = two_reviews();
        cx.update(|cx| detail.update(cx, |detail, _| detail.set_owner(Some(a.clone()))));

        // The handlers of the cards drawn in A's frame, held across the switch.
        let drawn_for_a = threads::handlers(detail, Some(a.clone()));
        cx.update(|cx| detail.update(cx, |detail, _| detail.set_owner(Some(b.clone()))));

        let thread = ThreadId::new("github", "1001");
        let window = cx.add_empty_window();
        window.update(|window, cx| (drawn_for_a.close)(&thread, window, cx));
        window.update(|window, cx| (drawn_for_a.post)(&thread, window, cx));
        let asked: Vec<DetailAsk> = asks.borrow().clone();
        assert_eq!(asked.len(), 2, "both controls asked");
        for ask in &asked {
            assert_eq!(
                ask.review,
                Some(a.clone()),
                "the ask names the review whose drawing made it"
            );
        }
        assert!(matches!(asked[0].event, DetailEvent::ReplyClose));
        assert!(matches!(asked[1].event, DetailEvent::ReplyPost));

        // The thread has the same id in both reviews; folding A's card must not
        // fold what B now shows.
        window.update(|window, cx| (drawn_for_a.fold)(&thread, window, cx));
        assert!(
            !window.read(|cx| detail.read(cx).is_unfolded(&thread)),
            "A's card did not fold B's thread"
        );
        let drawn_for_b = threads::handlers(detail, Some(b.clone()));
        window.update(|window, cx| (drawn_for_b.fold)(&thread, window, cx));
        assert!(
            window.read(|cx| detail.read(cx).is_unfolded(&thread)),
            "B's own card folds its thread"
        );
    }
}
