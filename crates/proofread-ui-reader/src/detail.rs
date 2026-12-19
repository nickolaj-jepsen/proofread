use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::Button,
    button::ButtonVariants as _, button::Toggle, button::ToggleGroup, button::ToggleVariants as _,
    checkbox::Checkbox, diff::Diff, diff::DiffAnnotation, diff::DiffEvent, diff::DiffFile,
    diff::DiffGutterMarker, diff::DiffHunkSeparator, diff::DiffLinePosition, diff::DiffLineRange,
    diff::DiffSide, diff::DiffState, menu::DropdownMenu as _, menu::PopupMenuItem,
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    div, rems,
};
use proofread_comparison::{Reach, Side};
use proofread_coverage::{ChangeIdentity, CoverageMode};
use proofread_review::{
    ChangedLines, Comparison, ComparisonId, ComparisonTools, ComposerPlace, FileId, Finding,
    FindingId, LineSpan, MovedLines, ReviewKey, Shown,
};
use proofread_review_discussion::{Placement, ThreadCount, ThreadId};

mod bar;
mod cards;
mod drawn;
mod layout;
mod moved;
mod narrow;
mod selection;
pub mod threads;
mod tool_controls;
mod whitespace;

pub use narrow::{NarrowAsk, NarrowBar};
use tool_controls::ToolChoices;
pub use tool_controls::{EditorControl, FollowControl, ToolChoice};

use crate::composer::{self, ComposerView, Scope, Site};
use crate::coverage::{CoverageView, FileMark};
use crate::files::FileEntry;
use crate::lines::{self, Folding, Spot};
use crate::pick::LinePick;
use crate::presentation::{ComparisonPresentation, ShownFile};
use crate::scroll::{self, Layout, ReadFile, ReadingScroll};
use crate::{
    DETAIL_KEY_CONTEXT, GoToFile, ShowNextChange, ShowNextFile, ShowPreviousChange,
    ShowPreviousFile, SwitchDiffLayout, SwitchFilesView, SwitchWhitespace, WORKSPACE_KEY_CONTEXT,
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

const REMEMBERED_COMPARISONS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileNote {
    Problem(String),
    Failed(String),
    BeingRead,
}

pub type FileNotes = std::collections::HashMap<(ComparisonId, FileId), FileNote>;

#[derive(Clone, Debug)]
pub enum DetailEvent {
    WriteOnLine(Option<LinePick>),
    WriteOnFile,
    WriteOnComparison,
    Edit(FindingId),
    ComposerScope(Scope),
    ComposerSave,
    ComposerSuggest,
    ComposerDiscard,
    ComposerClose,
    Remove(FindingId),
    /// The reviewer pressed a plugin's finding action on a finding: the action's
    /// key, then the finding.
    RunAction(FindingId, String),
    PlaceUnmatched(FindingId),
    KeepUnmatched(FindingId),
    ReplyTo(ThreadId),
    SelectThread(ThreadId),
    SettleReply(ThreadId, discussion::ReplySettle),
    AskedOfThread(ThreadId, discussion::ThreadAsk),
    ReplyReview,
    ReplyPost,
    ReplyBack,
    ReplyClose,
    ReplyConnect(ThreadId),
    AllowAnalyzers(FileId),
    RetryRead(FileId),
    ReadingChoicesChanged,
    Narrow(NarrowAsk),
    FollowFile,
    OpenInEditor,
    ChooseReviewed {
        path: String,
        reviewed: bool,
    },
    LeftAfterItsEnd {
        review: ReviewKey,
        file: FileId,
        change: ChangeIdentity,
    },
}

impl DetailEvent {
    /// The composer belongs here too: after a switch the region holds the new
    /// review's composer, so an ask drawn from the old one's would save, discard
    /// or close the wrong words.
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
            | DetailEvent::ComposerSuggest
            | DetailEvent::ComposerDiscard
            | DetailEvent::ComposerClose
            | DetailEvent::ReplyTo(_)
            | DetailEvent::SelectThread(_)
            | DetailEvent::SettleReply(..)
            | DetailEvent::AskedOfThread(..)
            | DetailEvent::ReplyReview
            | DetailEvent::ReplyPost
            | DetailEvent::ReplyBack
            | DetailEvent::ReplyClose
            | DetailEvent::ReplyConnect(_) => true,
            DetailEvent::ReadingChoicesChanged
            | DetailEvent::Narrow(_)
            | DetailEvent::FollowFile
            | DetailEvent::OpenInEditor
            | DetailEvent::RetryRead(_)
            | DetailEvent::LeftAfterItsEnd { .. } => false,
        }
    }
}

/// Draft-local names (`finding-1`, a path, a thread id) collide between
/// reviews, so the owner captured where the control was drawn — not read when
/// the ask arrives — lets the workspace refuse an ask that belongs to a review
/// it no longer has open.
#[derive(Clone, Debug)]
pub struct DetailAsk {
    pub review: Option<ReviewKey>,
    pub event: DetailEvent,
}

#[derive(Clone, Debug)]
pub enum PluginIntent {
    ToolSelected(Option<String>),
    ComparisonObserved {
        comparison: Comparison,
        file: Option<FileId>,
    },
    ComparisonCleared,
}

/// The workspace applies each one before the call returns, not when effects
/// are next flushed as for an emitted [`DetailEvent`]: plugin work for a
/// comparison the detail has left must be gone by the frame that draws the
/// next one, and a chosen tool must show in that frame.
pub type PluginIntents = std::rc::Rc<dyn Fn(PluginIntent, &mut App)>;

#[derive(Clone, Copy)]
enum Leaving<'a> {
    Selection,
    Replaced(&'a ComparisonId),
    Cleared,
    Failed,
}

/// It exists only for what was actually painted: a file the reviewer passed
/// over before a frame drew it has none, so mere selection cannot mark it.
#[derive(Clone, Debug)]
struct Visit {
    review: ReviewKey,
    comparison: ComparisonId,
    file: FileId,
    change: ChangeIdentity,
    end_shown: bool,
    unmarked: bool,
}

#[derive(Clone)]
struct ShownComparison {
    files: Vec<ShownFile>,
    entries: Vec<FileEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeTotals {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

impl ChangeTotals {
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
    header: bool,
}

impl DetailPosition {
    pub fn restored(file: Option<FileId>, path: Option<String>, change: usize) -> Self {
        Self {
            file,
            path,
            change,
            header: false,
        }
    }

    pub fn file(&self) -> Option<&FileId> {
        self.file.as_ref()
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn change(&self) -> usize {
        self.change
    }

    pub fn at_path(path: impl Into<String>) -> Self {
        Self {
            file: None,
            path: Some(path.into()),
            change: 0,
            header: false,
        }
    }
}

/// It is a one-shot intent: the presentation consumes it, and a comparison
/// started after one already claimed it discards it. Without that claim, an
/// intent chosen for a selection the reviewer abandoned (another commit was
/// chosen while the followed read was still running) would hijack the next
/// presentation.
#[derive(Clone, Debug)]
struct Landing {
    position: DetailPosition,
    claimed: bool,
}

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

#[derive(Clone, Debug)]
struct NavState {
    file: usize,
    file_count: usize,
}

#[derive(Clone, Copy, Default)]
struct Drawn {
    drawn: bool,
    held: bool,
}

pub struct ReviewDetail {
    diff: Entity<DiffState>,
    scroll: ReadingScroll,
    choices: ReadingChoices,
    room_for_split: bool,
    one_sided: bool,
    narrow: Option<NarrowBar>,
    follow: Option<FollowControl>,
    editor: Option<EditorControl>,
    /// What is said of each file that was opened there, and `None` for no file.
    editor_notes: std::collections::HashMap<Option<FileId>, String>,
    /// Nothing that is drawn here is on screen.
    is_covered: bool,
    near_view: Vec<FileId>,
    tools: Arc<ComparisonTools>,
    wrap: bool,
    /// How far what is shown was prepared.
    reached: Option<Reach>,
    /// Prepares the comparison again to reach further.
    widening: Option<Task<()>>,
    tool_choices: ToolChoices,
    plugin_intents: PluginIntents,
    file_notes: FileNotes,
    comparison: Option<Comparison>,
    observed_file: Option<FileId>,
    shown: Option<ShownComparison>,
    drawn: drawn::DrawnFiles,
    positions: PositionMemory,
    landing: Option<Landing>,
    pending: Option<ComparisonId>,
    error: Option<String>,
    owner: Option<ReviewKey>,
    findings: Option<Vec<Finding>>,
    stands: finding_card::Stands,
    actions: std::rc::Rc<Vec<finding_card::ActionOffer>>,
    threads: Option<Vec<ShownThread>>,
    card_focus: std::collections::HashMap<String, (gpui_kit::FocusHandle, Subscription)>,
    change_scroll: gpui_kit::ScrollHandle,
    thread_provider: String,
    reply: Option<ReplyView>,
    reply_drawn: Drawn,
    reply_stage: Option<StageKind>,
    /// Drawn frames left in which a reply that is out of view is brought into it.
    reply_reveal: u8,
    unfolded: std::collections::HashSet<String>,
    /// The threads the reviewer folded to one line (`true`) or opened. The
    /// others are folded when they are resolved.
    folds: std::collections::HashMap<String, bool>,
    thread_note: Option<String>,
    /// Pressing a button elsewhere clears the diff's own selection, so a
    /// pointer user who chose a line and then reached for a command would
    /// otherwise lose it.
    picked: Option<LinePick>,
    /// Where the view was when the diff let go of its selection. Somewhere else
    /// the line is no longer what the reviewer is at.
    let_go_at: Option<scroll::TopLines>,
    reveal: Option<DiffLinePosition>,
    composer: Option<ComposerView>,
    waiting: Vec<ComposerPlace>,
    notice: Option<String>,
    composer_drawn: Drawn,
    crossed: Option<Crossing>,
    coverage: Option<CoverageView>,
    seen_under: Option<CoverageMode>,
    visit: Option<Visit>,
    collapsed_by_mark: std::collections::HashSet<FileId>,
    restoring: bool,
    scrolled_out: std::collections::HashSet<FileId>,
    not_remarked: std::collections::HashSet<FileId>,
    ends_seen: std::collections::HashMap<FileId, ChangeIdentity>,
    ends_carried: std::collections::HashMap<FileId, ChangeIdentity>,
    files_listed: bool,
    history: bool,
    end_words: Option<&'static str>,
    updated_paths: std::collections::BTreeSet<String>,
    /// It narrows the list and the stepping between files; nothing else
    /// (coverage, findings and the review's totals are about every file).
    listed: Option<(ComparisonId, std::collections::BTreeSet<FileId>)>,
    highlighter: crate::syntax::DiffHighlighter,
    _diff_subscription: Subscription,
    _theme_subscription: Subscription,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadingChoices {
    pub single_file: bool,
    pub split: bool,
    pub hide_whitespace: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Crossing {
    Next,
    Previous,
    PastLast,
    BeforeFirst,
}

impl EventEmitter<DetailAsk> for ReviewDetail {}

impl ReviewDetail {
    pub fn new(
        tools: Arc<ComparisonTools>,
        plugin_intents: PluginIntents,
        cx: &mut Context<Self>,
    ) -> Self {
        let highlighter = crate::syntax::DiffHighlighter::default();
        let colours = cx
            .try_global::<gpui_kit::component::Theme>()
            .map(crate::syntax::Colours::of);
        let diff = cx.new(|cx| {
            // Proofread marks changed words itself, through the highlighter.
            let diff = DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_mode(gpui_kit::component::diff::DiffMode::Unified)
                .with_inline_unit(None);
            match &colours {
                Some(colours) => {
                    diff.with_syntax_highlighter(highlighter.highlighter(colours.clone()))
                }
                None => diff,
            }
        });
        let theme_subscription = cx.observe_global::<gpui_kit::component::Theme>({
            let mut colours = colours;
            move |this, cx| {
                let now = crate::syntax::Colours::of(cx.theme());
                if colours
                    .as_ref()
                    .is_some_and(|colours| colours.same_as(&now))
                {
                    return;
                }
                colours = Some(now.clone());
                let highlighter = this.highlighter.highlighter(now);
                this.diff
                    .update(cx, |diff, cx| diff.set_syntax_highlighter(highlighter, cx));
            }
        });
        let diff_subscription = cx.subscribe(&diff, |this, _, event: &DiffEvent, cx| match event {
            DiffEvent::SelectionEnded(range) => {
                this.picked = Some(LinePick {
                    path: range.path().to_string(),
                    side: side_of(range.end_side()),
                    line: range.end(),
                });
            }
            DiffEvent::SelectionChanged(None) => {
                this.let_go_at = Some(this.scroll.top_lines(cx));
            }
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
            one_sided: false,
            narrow: None,
            follow: None,
            near_view: Vec::new(),
            tools,
            wrap: true,
            reached: None,
            widening: None,
            tool_choices: ToolChoices::default(),
            plugin_intents,
            file_notes: FileNotes::default(),
            comparison: None,
            observed_file: None,
            shown: None,
            drawn: Default::default(),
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
            reply_reveal: 0,
            unfolded: std::collections::HashSet::new(),
            folds: std::collections::HashMap::new(),
            thread_note: None,
            editor: None,
            editor_notes: std::collections::HashMap::new(),
            is_covered: false,
            picked: None,
            let_go_at: None,
            reveal: None,
            composer: None,
            composer_drawn: Drawn::default(),
            waiting: Vec::new(),
            notice: None,
            crossed: None,
            coverage: None,
            seen_under: None,
            visit: None,
            collapsed_by_mark: Default::default(),
            restoring: false,
            scrolled_out: Default::default(),
            not_remarked: Default::default(),
            ends_seen: Default::default(),
            ends_carried: Default::default(),
            files_listed: false,
            history: false,
            end_words: None,
            updated_paths: Default::default(),
            listed: None,
            actions: Default::default(),
            highlighter,
            _diff_subscription: diff_subscription,
            _theme_subscription: theme_subscription,
        }
    }

    pub fn has_status(&self) -> bool {
        self.pending.is_some() || self.error.is_some()
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    pub fn set_findings(&mut self, findings: Option<Vec<Finding>>, cx: &mut Context<Self>) {
        if self.findings != findings {
            self.findings = findings;
            self.keep_lines_in_use_drawn(cx);
            cx.notify();
        }
    }

    pub fn set_owner(&mut self, owner: Option<ReviewKey>) {
        self.owner = owner;
    }

    pub fn set_composer(&mut self, composer: Option<ComposerView>, cx: &mut Context<Self>) {
        let same = self
            .composer
            .as_ref()
            .zip(composer.as_ref())
            .is_some_and(|(held, new)| held.input.entity_id() == new.input.entity_id());
        self.composer = composer;
        if !same {
            self.composer_drawn = Drawn::default();
            self.widen(cx);
        }
        cx.notify();
    }

    pub fn set_waiting(&mut self, waiting: Vec<ComposerPlace>, cx: &mut Context<Self>) {
        if self.waiting != waiting {
            self.waiting = waiting;
            self.widen(cx);
            cx.notify();
        }
    }

    pub fn set_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        if self.notice != notice {
            self.notice = notice;
            cx.notify();
        }
    }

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

    pub fn set_stands(&mut self, stands: finding_card::Stands, cx: &mut Context<Self>) {
        if self.stands != stands {
            self.stands = stands;
            cx.notify();
        }
    }

    pub fn set_threads(
        &mut self,
        threads: Option<Vec<ShownThread>>,
        provider: String,
        cx: &mut Context<Self>,
    ) {
        if self.threads != threads || self.thread_provider != provider {
            self.fold_the_newly_resolved(threads.as_deref().unwrap_or_default());
            self.threads = threads;
            self.thread_provider = provider;
            self.keep_lines_in_use_drawn(cx);
            cx.notify();
        }
    }

    pub fn thread_provider(&self) -> &str {
        &self.thread_provider
    }

    pub fn thread_count(&self, path: &str) -> ThreadCount {
        ThreadCount::of(
            self.threads
                .iter()
                .flatten()
                .filter(|shown| shown.shown_path() == Some(path))
                .map(|shown| &shown.thread),
        )
    }

    pub(crate) fn reveal_thread(&mut self, placement: &Placement, cx: &mut Context<Self>) -> bool {
        let (path, line) = match placement {
            Placement::Line {
                path, side, line, ..
            } => (path, Some((*side, *line))),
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

    pub fn set_coverage(&mut self, coverage: Option<CoverageView>, cx: &mut Context<Self>) {
        let restoring = self.restoring;
        if self.coverage != coverage {
            // What was seen under another mode is not evidence for this one:
            // Manual and Off keep no record of the end, and Automatic starts
            // from what is on screen now.
            if self.coverage.as_ref().map(|view| view.mode) != coverage.as_ref().map(|v| v.mode) {
                self.visit = None;
            }
            if let Some(view) = &coverage
                && self
                    .seen_under
                    .replace(view.mode)
                    .is_some_and(|before| before != view.mode)
            {
                self.scroll.forget_ends();
                self.ends_seen.clear();
                self.ends_carried.clear();
                self.scrolled_out.clear();
            }
            self.coverage = coverage;
            if self.reconcile_collapses(restoring, cx) && restoring {
                // The files that collapsed moved what the place was restored to.
                self.restoring = false;
                self.scroll.bring_to_top(cx);
            }
            cx.notify();
        }
    }

    fn toggle_collapsed(&mut self, path: &str, cx: &mut Context<Self>) {
        let collapsed = !self.scroll.is_collapsed(path);
        self.diff.update(cx, |diff, cx| {
            diff.set_file_collapsed(path, collapsed, cx);
        });
        self.scroll.note_toggled(path, collapsed);
        cx.notify();
    }

    /// A file the reviewer opened by hand stays open until its mark changes.
    fn reconcile_collapses(&mut self, placed_next: bool, cx: &mut Context<Self>) -> bool {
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
        let changes: Vec<(usize, bool)> = shown
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                let collapsed = reviewed.contains(&file.file);
                (collapsed != self.collapsed_by_mark.contains(&file.file))
                    .then_some((index, collapsed))
            })
            .collect();
        self.collapsed_by_mark = shown
            .files
            .iter()
            .map(|file| &file.file)
            .filter(|file| reviewed.contains(*file))
            .cloned()
            .collect();
        self.scroll.collapse_many(&changes, placed_next, cx);
        !changes.is_empty()
    }

    fn collecting_automatically(&self) -> bool {
        self.coverage
            .as_ref()
            .is_some_and(|view| view.mode == CoverageMode::Automatic)
    }

    fn visiting(&self) -> bool {
        self.collecting_automatically() && self.layout() == Layout::Single
    }

    /// Whether some of what changed in the file is not on show. Its end says
    /// nothing then: the automatic rule leaves the file to the reviewer.
    fn hides_changes(&self, path: &str) -> bool {
        let files = self.shown.iter().flat_map(|shown| &shown.files);
        { files }.any(|file| file.path == path && file.whitespace_hidden > 0)
    }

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

    fn end_painted(&mut self, path: &str, visible: bool, cx: &mut Context<Self>) {
        if !visible || !self.visiting() || self.selected_file_path().as_deref() != Some(path) {
            return;
        }
        if self.hides_changes(path) {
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

    pub fn carry_visit_into(&mut self, next: &Comparison) {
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

    pub fn note_unmarked(&mut self, cx: &mut Context<Self>) {
        self.visit = self.visit_of_selected(false, true);
        if let Some(file) = self.selected_file_id() {
            self.not_remarked.insert(file);
        }
        cx.notify();
    }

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

    pub fn file_mark(&self, file: &FileId) -> Option<&FileMark> {
        self.coverage.as_ref()?.marks.get(file)
    }

    pub fn coverage_progress(&self) -> Option<&crate::coverage::Progress> {
        let view = self.coverage.as_ref().filter(|view| view.mode.is_shown())?;
        view.progress.as_ref()
    }

    pub fn finding_ids_in_file(&self, file: &FileId) -> Vec<proofread_review::FindingId> {
        self.findings
            .as_deref()
            .map_or_else(Vec::new, |findings| per_file::ids_in_file(findings, file))
    }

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

    pub fn changed_in_update(&self, path: &str) -> bool {
        self.updated_paths.contains(path)
    }

    pub fn finding_count(&self, file: &FileId) -> usize {
        self.findings
            .as_deref()
            .map_or(0, |findings| per_file::count_in_file(findings, file))
    }

    pub fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    pub fn selected_file_id(&self) -> Option<FileId> {
        self.selected().map(|file| file.file.clone())
    }

    fn selected(&self) -> Option<&ShownFile> {
        self.shown.as_ref()?.files.get(self.scroll.file())
    }

    pub fn file_at_path(&self, path: &str) -> Option<FileId> {
        self.shown
            .as_ref()?
            .files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.file.clone())
    }

    /// Takes effect on the next frame; it is the workspace's own observation,
    /// so it does not ask for one.
    pub fn set_files_listed(&mut self, listed: bool) {
        self.files_listed = listed;
    }

    pub fn set_history(&mut self, history: bool) {
        self.history = history;
    }

    fn follows_scroll(&self) -> bool {
        self.files_listed || self.history
    }

    pub fn reading_choices(&self) -> ReadingChoices {
        self.choices
    }

    /// Restore the reviewer's remembered choices. It is not a change they made,
    /// so nothing is announced.
    pub fn restore_reading_choices(&mut self, choices: ReadingChoices, cx: &mut Context<Self>) {
        if self.choices != choices {
            self.choices = choices;
            self.apply_whitespace(cx);
            cx.notify();
        }
    }

    pub fn set_room_for_split(&mut self, room: bool) {
        self.room_for_split = room;
    }

    pub fn set_narrow(&mut self, narrow: Option<NarrowBar>) {
        self.narrow = narrow;
    }

    fn drawn_split(&self) -> bool {
        self.choices.split && self.room_for_split && !self.one_sided
    }

    fn holds_one_side(&self) -> bool {
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        if self.layout() == Layout::Single {
            return shown
                .files
                .get(self.scroll.file())
                .is_some_and(|file| file.one_sided);
        }
        let mut with_text = shown
            .files
            .iter()
            .filter(|file| !file.lines.is_empty())
            .peekable();
        with_text.peek().is_some() && with_text.all(|file| file.one_sided)
    }

    fn split_name(&self) -> &'static str {
        if !self.room_for_split {
            "Split, when the window is wider"
        } else if self.one_sided {
            "Split, for files with two sides"
        } else {
            "Split"
        }
    }

    fn split_note(&self) -> Option<&'static str> {
        (self.choices.split && !self.room_for_split && !self.one_sided)
            .then_some("Unified for now: Split needs a wider window")
    }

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

    pub fn switch_diff_layout(&mut self, cx: &mut Context<Self>) {
        self.choices.split = !self.choices.split;
        cx.emit(DetailAsk {
            review: self.owner.clone(),
            event: DetailEvent::ReadingChoicesChanged,
        });
        self.reveal_selected(cx);
    }

    pub fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.diff.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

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
        self.picked = Some(pick.clone());
        self.focus_diff(window, cx);
        Some(pick)
    }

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

    /// The line that another program should show of the file being read: the
    /// selected one, or the first change from the top of the view on. It is one
    /// of the new version, unless nothing is left of the file there.
    pub fn line_to_open(&self, cx: &App) -> Option<(Side, usize)> {
        let file = self.selected()?;
        let diff = self.diff.read(cx);
        let is_where_it_was = || self.let_go_at.as_ref() == Some(&self.scroll.top_lines(cx));
        let selected = (diff.selected_lines().is_some() || is_where_it_was())
            .then(|| self.selected_line(cx))
            .flatten()
            .filter(|selected| selected.path == file.path);
        let found = match selected {
            Some(LinePick { side, line, .. }) => lines::newest_of(&file.lines, Spot { side, line }),
            None => {
                let shown = lines::shown(&file.lines, Folding::of(diff));
                let rows = lines::rows(&file.lines, self.drawn_split());
                let spot = |at: DiffLinePosition| {
                    (at.path().as_ref() == file.path.as_str()).then(|| Spot {
                        side: side_of(at.side()),
                        line: at.line(),
                    })
                };
                let top = match self.scroll.line_put_at_top(cx) {
                    Some(line) => lines::top_row(&file.lines, &shown, &rows, [spot(line), None]),
                    None => {
                        let tops = self.scroll.top_lines(cx).map(|top| spot(top?));
                        let top = lines::top_row(&file.lines, &shown, &rows, tops);
                        let covered = self.scroll.covered_rows(&file.path, cx);
                        top.map(|top| lines::rows_below(&shown, &rows, top, covered))
                    }
                };
                lines::change_from(&file.lines, &rows, top.unwrap_or(0))
            }
        };
        found.map(|spot| (spot.side, spot.line))
    }

    /// The lines of the selected run in order, on the side the run ends on. A
    /// run that starts on the other side is just its last line.
    pub fn selected_run(&self, cx: &App) -> Vec<LinePick> {
        let Some(range) = self.diff.read(cx).selected_lines() else {
            return self.picked.iter().cloned().collect();
        };
        let side = side_of(range.end_side());
        let (from, to) = if range.side() == range.end_side() {
            (
                range.start().min(range.end()),
                range.start().max(range.end()),
            )
        } else {
            (range.end(), range.end())
        };
        (from..=to)
            .map(|line| LinePick {
                path: range.path().to_string(),
                side,
                line,
            })
            .collect()
    }

    fn clear_line_selection(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
    }

    pub fn reveal_finding(&mut self, finding: &Finding, cx: &mut Context<Self>) -> bool {
        let Some(file) = finding.shown_file() else {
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
                self.scroll.collapse(&path, false, cx);
                self.scroll.bring_file_to_top(&path, cx);
            }
        }
        cx.notify();
        true
    }

    pub fn has_comparison(&self) -> bool {
        self.shown.is_some()
    }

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
        let Ok(presentation) =
            ComparisonPresentation::reaching(&one, &self.tools, self.wanted_reach())
        else {
            return false;
        };
        let Some(mut prepared) = presentation.shown().into_iter().next() else {
            return false;
        };
        prepared.hide_whitespace(self.choices.hide_whitespace);
        let Some(shown) = self.shown.as_mut() else {
            return false;
        };
        if shown.files[index].path != prepared.path {
            return false;
        }
        let read = read_file(&prepared);
        self.highlighter.extend(presentation.placements());
        let (added, removed) = prepared.line_counts();
        shown.entries[index] =
            FileEntry::of(changed, prepared.unsupported.is_some()).with_lines(added, removed);
        shown.files[index] = prepared;
        self.comparison = Some(updated.clone());
        let folded = self.lines_to_keep_open(cx);
        self.scroll.set_kept_open(folded);
        self.scroll.replace_file(index, read, cx);
        cx.notify();
        true
    }

    /// Tells the plugins of the file on screen again, once its comparison holds
    /// content it did not hold when they were first told.
    pub fn observe_filled(&mut self, cx: &mut Context<Self>) {
        self.observed_file = None;
        self.observe_current_file(cx);
    }

    pub fn begin_comparison(&mut self, comparison: &ComparisonId, cx: &mut Context<Self>) {
        claim_landing(&mut self.landing);
        self.reset(Leaving::Replaced(comparison), cx);
        self.pending = Some(comparison.clone());
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

    pub fn end_with(&mut self, words: &'static str, cx: &mut Context<Self>) {
        self.end_words = Some(words);
        cx.notify();
    }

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

    pub fn show_problem(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.pending = None;
        self.reset(Leaving::Failed, cx);
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        self.fail(message, cx);
    }

    fn reset(&mut self, why: Leaving<'_>, cx: &mut Context<Self>) {
        self.settle_visit(why, cx);
        self.remember_shown();
        self.clear_line_selection(cx);
        self.crossed = None;
        self.shown = None;
        self.drawn.clear();
        self.comparison = None;
        self.end_words = None;
        self.editor_notes.clear();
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

    fn remember_shown(&mut self) {
        let (Some(comparison), Some(position)) = (self.comparison.as_ref(), self.position()) else {
            return;
        };
        self.positions.remember(comparison.id(), position);
    }

    fn present(
        &mut self,
        comparison: &Comparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        self.comparison = Some(comparison.clone());
        self.diff.update(cx, |diff, cx| {
            diff.set_context_lines(presentation.reach().context(), cx);
        });
        self.reached = Some(presentation.reach().clone());
        if self
            .listed
            .as_ref()
            .is_some_and(|(computed_for, _)| computed_for != comparison.id())
        {
            self.listed = None;
        }
        let mut shown = presentation.shown();
        for file in &mut shown {
            file.hide_whitespace(self.choices.hide_whitespace);
        }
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
                    let (added, removed) = file.line_counts();
                    entry.with_lines(added, removed)
                })
                .collect()
        };
        self.highlighter.replace(presentation.placements());
        self.highlighter
            .hide_whitespace(self.choices.hide_whitespace);
        self.scroll.load(shown.iter().map(read_file).collect());
        self.collapsed_by_mark.clear();
        for (file, change) in std::mem::take(&mut self.ends_carried) {
            if let Some(shown) = shown.iter().find(|shown| shown.file == file) {
                self.scroll.mark_ended(&shown.path);
                self.ends_seen.insert(file, change);
            }
        }
        self.drawn.clear();
        self.shown = Some(ShownComparison {
            files: shown,
            entries,
        });
        // The Reviewed files are collapsed before the diff is first handed its
        // files, so the place the reviewer lands on is where they read.
        self.reconcile_collapses(false, cx);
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
        self.observe_current_file(cx);
        self.settle_visit(Leaving::Selection, cx);
        self.restoring = true;
        // It was prepared without knowing what is on its lines, and the count
        // of unchanged lines may have changed since.
        self.widen(cx);
        cx.notify();
    }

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

    /// The remembered positions go with it: they describe comparisons of the
    /// review being left, and the next review may name the same commit (a second
    /// clone of one repository, for instance) without being the same review.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.landing = None;
        self.reset(Leaving::Cleared, cx);
        self.positions.forget_all();
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

    /// The visit is settled here, once, so the next comparison's presentation
    /// cannot judge a file of the review that was left.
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
        self.reply_reveal = 0;
        self.unfolded.clear();
        self.folds.clear();
        self.thread_note = None;
        self.composer = None;
        self.composer_drawn = Drawn::default();
        self.waiting.clear();
        self.notice = None;
        self.coverage = None;
        self.listed = None;
        self.updated_paths.clear();
        self.reveal = None;
        self.pending = None;
        self.landing = None;
        self.reset(Leaving::Cleared, cx);
        (self.plugin_intents)(PluginIntent::ComparisonCleared, cx);
        cx.notify();
    }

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
        self.landing = None;
        self.reset(Leaving::Failed, cx);
        self.error = Some(message.into());
        cx.notify();
    }

    pub fn show_next_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(1, cx);
    }

    pub fn show_previous_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(-1, cx);
    }

    fn is_listed(&self, index: usize) -> bool {
        match (&self.listed, &self.shown) {
            (Some((_, keep)), Some(shown)) => shown
                .entries
                .get(index)
                .is_some_and(|entry| keep.contains(entry.id())),
            _ => true,
        }
    }

    fn listed_neighbour(&self, from: usize, forward: bool) -> Option<usize> {
        let count = self.shown.as_ref()?.files.len();
        if forward {
            (from + 1..count).find(|index| self.is_listed(*index))
        } else {
            (0..from).rev().find(|index| self.is_listed(*index))
        }
    }

    pub fn show_next_file(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.listed_neighbour(self.scroll.file(), true) else {
            return;
        };
        self.scroll.select(next, 0, true);
        self.reveal_file(cx);
    }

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

    pub fn file_entries(&self) -> &[FileEntry] {
        self.shown
            .as_ref()
            .map_or(&[], |shown| shown.entries.as_slice())
    }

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

    pub fn lists_file(&self, file: &FileId) -> bool {
        self.listed
            .as_ref()
            .is_none_or(|(_, keep)| keep.contains(file))
    }

    pub fn selected_file_index(&self) -> Option<usize> {
        self.shown.as_ref().map(|_| self.scroll.file())
    }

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

    pub fn selected_file_path(&self) -> Option<String> {
        self.selected().map(|file| file.path.clone())
    }

    pub fn position(&self) -> Option<DetailPosition> {
        let file = self.selected();
        self.shown.as_ref()?;
        Some(DetailPosition {
            file: file.map(|held| held.file.clone()),
            path: file.map(|held| held.path.clone()),
            change: file.map_or(0, |held| held.count_among_all(self.scroll.change())),
            header: self.scroll.at_header(),
        })
    }

    pub fn land_next_on(&mut self, position: DetailPosition) {
        self.landing = Some(Landing {
            position,
            claimed: false,
        });
    }

    pub fn shows_comparison(&self, comparison: &ComparisonId) -> bool {
        self.shown.is_some()
            && self
                .comparison
                .as_ref()
                .is_some_and(|held| held.id() == comparison)
    }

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
        self.scroll.open_current(cx);
        self.reveal_change(cx);
    }

    fn reveal_file(&mut self, cx: &mut Context<Self>) {
        self.restoring = false;
        self.settle_visit(Leaving::Selection, cx);
        self.crossed = None;
        self.clear_line_selection(cx);
        self.sync_diff(cx);
        self.scroll.bring_to_top(cx);
        self.observe_current_file(cx);
        cx.notify();
    }

    fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let layout = self.layout();
        let folded = self.lines_to_keep_open(cx);
        self.scroll.set_kept_open(folded);
        self.scroll.show(layout, cx);
        self.one_sided = self.holds_one_side();
        let split = self.drawn_split();
        self.scroll.set_split(split, cx);
    }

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
        self.observe_current_file(cx);
        cx.notify();
    }

    fn nav_state(&self) -> Option<NavState> {
        let shown = self.shown.as_ref()?;
        Some(NavState {
            file: self.scroll.file() + 1,
            file_count: shown.files.len(),
        })
    }
}

impl ReviewDetail {
    fn choose_files_view(&mut self, single_file: bool, cx: &mut Context<Self>) {
        if self.choices.single_file != single_file {
            self.switch_files_view(cx);
        }
    }

    fn choose_diff_layout(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.choices.split != split {
            self.switch_diff_layout(cx);
        }
    }
}

fn claim_landing(landing: &mut Option<Landing>) {
    match landing.as_mut() {
        Some(intent) if !intent.claimed => intent.claimed = true,
        Some(_) => *landing = None,
        None => {}
    }
}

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
    let change = files[index].change_counted(position.change);
    Some((index, change, found.is_some()))
}

impl ReviewDetail {
    /// Whether the line above the diff is drawn, which is where a message about
    /// the file being read stands.
    fn draws_the_bar(&self) -> bool {
        !self.has_status() && self.nav_state().is_some_and(|nav| nav.file_count > 0)
    }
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
                    .text_size(proofread_theme::BODY)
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
                    .text_size(proofread_theme::BODY)
                    .text_color(theme.muted_foreground)
                    .child(error.clone()),
            );
        }
        let Some(nav) = self.nav_state() else {
            return root;
        };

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
                    .text_size(proofread_theme::BODY)
                    .text_color(theme.muted_foreground)
                    .child("This comparison has no changed files."),
            );
        }
        root = root.children(self.render_bar(nav, cx));
        let whole_change = self.render_whole_change(cx);
        root = root.children(whole_change);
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

fn side_of(side: DiffSide) -> Side {
    match side {
        DiffSide::Original => Side::Original,
        _ => Side::Modified,
    }
}

fn diff_side(side: Side) -> DiffSide {
    match side {
        Side::Original => DiffSide::Original,
        Side::Modified => DiffSide::Modified,
    }
}

const DRAFT_WAITING: &str = "proofread-draft-waiting/";

fn marker_is_a_draft(id: &ElementId) -> bool {
    matches!(id, ElementId::Name(name) if name.starts_with(DRAFT_WAITING))
}

const ANCHOR: &str = "proofread-anchor/";

const ANCHOR_EVERY: usize = 8;
const ANCHORS_PER_FILE: usize = 400;

fn anchor_path(id: &ElementId) -> Option<String> {
    match id {
        ElementId::Name(name) => name
            .strip_prefix(ANCHOR)
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, path)| path.to_owned()),
        _ => None,
    }
}

const END_OF_THE_REVIEW: &str = "End of the review";
const END_OF_THE_COMMIT: &str = "End of the commit";

fn change_start(path: &str, change: &proofread_review::ChangedLines) -> Option<DiffLinePosition> {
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

fn read_file(file: &ShownFile) -> ReadFile {
    ReadFile {
        path: file.path.clone(),
        document: file.document.clone(),
        has_text: file.unsupported.is_none(),
        changes: file
            .changes
            .iter()
            .map(|change| change_start(&file.path, change))
            .collect(),
    }
}

#[derive(Clone)]
struct HeaderInfo {
    old_path: Option<String>,
    kind: Option<String>,
    reason: Option<String>,
    note: Option<String>,
    brief: String,
    changes: usize,
    current: usize,
    /// What the current change is inside, such as `fn load`.
    scope: Option<String>,
    /// Where the current change moved to or from.
    moved: Option<String>,
    whitespace: Option<String>,
    /// The lines selected in this file, in words, while a finding can be
    /// written on them.
    selection: Option<String>,
    selected: bool,
    file_before: bool,
    file_after: bool,
    reading: Option<String>,
    retry: Option<FileId>,
    coverage: Option<HeaderCoverage>,
    draft_waiting: bool,
    findings: usize,
    threads: ThreadCount,
    collapsed: bool,
}

#[derive(Clone)]
struct HeaderCoverage {
    mark: FileMark,
    rule: Option<&'static str>,
    held: bool,
    notice: Option<String>,
    first_unreviewed: Option<FileId>,
}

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
        // To the pane's inset, past the Kit's own three quarters of a rem.
        .pr(rems(proofread_theme::INSET.0 - 0.75))
        .child(
            // The Kit paints the heading's surface and offers no colour for it:
            // this covers its padding, its collapse button and the row.
            div()
                .absolute()
                .top(rems(-0.25))
                .bottom(rems(-0.25))
                .left(rems(-1.75))
                .right(rems(-0.75))
                .bg(proofread_theme::look(cx).band),
        )
        .child(collapse_target(&path, detail, cx))
        .child(sentinels.header_sentinel(&path))
        .child(
            div()
                .flex()
                .min_h_8()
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
                    info.filter(|info| info.collapsed && info.threads.total > 0)
                        .map(|info| {
                            let words = info.threads.words("");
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
                        .flex_shrink_0()
                        .gap_1()
                        .text_size(proofread_theme::SMALL)
                        .child(count_pill('+', file.additions(), theme.success, theme))
                        .child(count_pill(
                            '\u{2212}',
                            file.deletions(),
                            theme.danger,
                            theme,
                        ))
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
                .children(info.and_then(|info| info.moved.clone()).map(|words| {
                    div()
                        .id(format!("proofread-file-moved/{path}"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(words.clone())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.foreground)
                        .child(words)
                }))
                .children(info.and_then(|info| info.whitespace.clone()).map(|words| {
                    div()
                        .id(format!("proofread-file-whitespace/{path}"))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(words.clone())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(words)
                }))
                // It takes the room that is left and asks for none, so it never
                // pushes the commands to a second line.
                .child(
                    div()
                        .flex_1()
                        .w_0()
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .children(info.and_then(|info| info.scope.clone()).map(|scope| {
                            div()
                                .id(format!("proofread-file-scope/{path}"))
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!("The change is in {scope}"))
                                .truncate()
                                .child(scope)
                        })),
                )
                .children(
                    info.and_then(|info| info.selection.clone())
                        .map(|lines| write_on_selection(&path, &lines, detail, owner.clone())),
                )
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
                    .small()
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

/// The Kit's collapse button is 17 pixels in a heading twice as high. This
/// lies over it and takes the clicks of the heading's whole start; the button
/// keeps its name and the keyboard.
fn collapse_target(path: &str, detail: &Entity<ReviewDetail>, cx: &App) -> impl IntoElement {
    let detail = detail.clone();
    let file = path.to_owned();
    let hover = cx.theme().foreground.opacity(0.06);
    div()
        .id(format!("proofread-file-collapse/{path}"))
        .test_support()
        .absolute()
        .top(rems(-0.25))
        .bottom(rems(-0.25))
        .left(rems(-1.75))
        .w(rems(1.75))
        .occlude()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, _, cx| {
            detail.update(cx, |detail, cx| detail.toggle_collapsed(&file, cx));
        })
}

fn count_pill(
    sign: char,
    count: usize,
    colour: gpui_kit::Hsla,
    theme: &gpui_kit::component::Theme,
) -> impl IntoElement {
    div()
        .px_1()
        .rounded(theme.radius)
        .text_color(if count == 0 {
            theme.muted_foreground
        } else {
            theme.foreground
        })
        .bg(colour.opacity(if count == 0 {
            0.
        } else {
            proofread_theme::REF_TINT
        }))
        .child(format!("{sign}{count}"))
}

fn write_on_selection(
    path: &str,
    lines: &str,
    detail: &Entity<ReviewDetail>,
    owner: Option<ReviewKey>,
) -> Button {
    let detail = detail.clone();
    Button::new(ElementId::Name(
        format!("proofread-write-on-selection/{path}").into(),
    ))
    .small()
    .outline()
    .flex_shrink_0()
    .icon(Icon::new(IconName::Plus))
    .label(format!("Finding on {lines}"))
    .tooltip("Write a finding on the selected lines \u{b7} press c")
    .on_click(move |_, _, cx| {
        let owner = owner.clone();
        detail.update(cx, |_, cx| {
            cx.emit(DetailAsk {
                review: owner,
                event: DetailEvent::WriteOnLine(None),
            })
        });
    })
}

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
                // As high as the heading's row: its label alone is a thin
                // target beside the lines of code.
                .pl_2()
                .py(rems((2. - 0.875 * 1.25) / 2.))
                .checked(reviewed)
                .tooltip(if reviewed {
                    "Remove the Reviewed mark from this file \u{b7} press u"
                } else {
                    "Mark this file Reviewed and go to the next file that is not \u{b7} press r"
                })
                .on_click(handler),
        )
}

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
                        .small()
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

fn change_controls(
    path: &str,
    info: &HeaderInfo,
    detail: &Entity<ReviewDetail>,
) -> impl IntoElement {
    let label = format!("Change {} of {}", info.current + 1, info.changes);
    let step = |id: &'static str,
                icon: IconName,
                name: &'static str,
                tooltip: &'static str,
                action: &'static dyn gpui_kit::Action,
                delta: isize| {
        let detail = detail.clone();
        let path = path.to_owned();
        Button::new(ElementId::Name(format!("{id}/{path}").into()))
            .icon(Icon::new(icon))
            .small()
            .ghost()
            .accessibility_label(format!("{name} in {path}"))
            .tooltip_with_action(tooltip, action, Some(DETAIL_KEY_CONTEXT))
            .on_click(move |_, _, cx| {
                let path = path.clone();
                detail.update(cx, |detail, cx| detail.step_in_file(&path, delta, cx));
            })
    };
    let back = match (info.current, info.file_before) {
        (0, true) => "Previous change, in the file before",
        (0, false) => "This is the first change of the review",
        _ => "Previous change",
    };
    let on = match (info.current + 1 == info.changes, info.file_after) {
        (true, true) => "Next change, in the next file",
        (true, false) => "This is the last change of the review",
        _ => "Next change",
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(proofread_theme::SMALL)
        .child(
            div()
                .id(format!("proofread-file-change/{path}"))
                .role(if info.selected {
                    Role::Status
                } else {
                    Role::Label
                })
                .test_support()
                .aria_label(label.clone())
                .child(label),
        )
        .child(step(
            "proofread-file-previous-change",
            IconName::ChevronUp,
            "Previous change",
            back,
            &ShowPreviousChange,
            -1,
        ))
        .child(step(
            "proofread-file-next-change",
            IconName::ChevronDown,
            "Next change",
            on,
            &ShowNextChange,
            1,
        ))
}

impl ReviewDetail {
    fn render_diff(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sentinels = self.scroll.sentinels();
        let anchors = sentinels.clone();
        // The diff keeps one marker for a line, the first it is given: what the
        // reviewer is doing comes before what orients them.
        let mut markers: Vec<DiffGutterMarker> = self.cursor_marker(cx).into_iter().collect();
        markers.extend(self.waiting_markers());
        markers.extend(self.moved_markers());
        if let Some(file) = self.selected() {
            let change = self.drawn.current_change(file, self.scroll.change());
            markers.extend_from_slice(&change);
        }
        markers.extend(self.moved_bars());
        markers.extend(self.anchor_markers(cx));
        let cursor_sentinels = sentinels.clone();
        let anchoring = self.anchors_lines();
        let header_detail = cx.entity();
        let selection = (self.findings.is_some() && self.composer.is_none())
            .then(|| self.diff.read(cx).selected_lines())
            .flatten();
        let owner = self.owner.clone();
        let header_owner = owner.clone();
        let diff = Diff::new(&self.diff)
            .soft_wrap(self.wrap)
            .hunk_separator(DiffHunkSeparator::Simple)
            .sticky_header(true)
            .render_header(move |file, _, cx| {
                let info = header_detail
                    .read(cx)
                    .header_info(file.path().as_ref(), selection.as_ref());
                file_header(
                    file,
                    info.as_ref(),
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
                if let Some((shape, path)) = moved::shape_of(marker.id()) {
                    let anchor = anchoring.then(|| anchors.anchor_sentinel(path));
                    return moved::render_marker(marker, shape, anchor, cx);
                }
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
        // A collapsed file has no last line on show: its end is not drawn, and
        // the room under the last file hangs on that file's header instead.
        let mut ends = self.ends_of_diff(cx);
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
        let end_words = self.end_words.unwrap_or(if self.history {
            END_OF_THE_COMMIT
        } else {
            END_OF_THE_REVIEW
        });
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
            folds: self.folds.clone(),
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

    /// Where each held file's diff ends: its last line the diff shows unless
    /// the reviewer expands it.
    fn ends_of_diff(&self, cx: &App) -> Vec<(String, DiffLinePosition)> {
        if !self.follows_scroll() {
            return Vec::new();
        }
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let held = match self.layout() {
            Layout::Continuous => 0..shown.files.len(),
            Layout::Single => {
                let at = self.scroll.file().min(shown.files.len());
                at..(at + 1).min(shown.files.len())
            }
        };
        let folding = Folding::of(self.diff.read(cx));
        held.map(|index| (index, &shown.files[index]))
            .filter(|(_, file)| file.unsupported.is_none())
            .filter_map(|(index, file)| {
                let drawn = self.drawn.file(index, file, folding);
                let end = drawn.end_with_open(self.scroll.kept_open())?;
                Some((file.path.clone(), end))
            })
            .collect()
    }

    fn has_end_of_diff(&self) -> bool {
        self.follows_scroll()
            && self.selected().is_some_and(|file| {
                file.unsupported.is_none() && file.lines.iter().any(|line| line.is_changed())
            })
    }

    /// Asked for while a header is drawn, so only the files in view cost it.
    /// The diff may be drawing it from inside its own update: nothing here may
    /// read the diff, and `selection` is what it had selected before.
    fn header_info(&self, path: &str, selection: Option<&DiffLineRange>) -> Option<HeaderInfo> {
        let index = self.scroll.index_of(path)?;
        let shown = self.shown.as_ref()?;
        let (file, entry) = (shown.files.get(index)?, shown.entries.get(index)?);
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
        let current = if index == selected {
            self.scroll.change()
        } else {
            0
        };
        let plain = entry.change().is_plain();
        let note = entry.change().header_note().map(str::to_owned).or_else(|| {
            // A file can be in the change with no line changed and no
            // other change the source could name. Where no mode was
            // declared that looks exactly like a mode-only change, so
            // the header does not claim that nothing changed.
            let unexplained = plain
                && file.changes.is_empty()
                && file.whitespace_hidden == 0
                && file.unsupported.is_none();
            unexplained.then(|| match &file.summary {
                Some(summary) => summary.clone(),
                None if self.comparison.as_ref().is_some_and(|c| !c.modes_known()) => {
                    "No lines changed · file modes not known".to_owned()
                }
                None => "No lines changed".to_owned(),
            })
        });
        Some(HeaderInfo {
            old_path: entry.old_path().map(str::to_owned),
            kind: (!plain).then(|| entry.label()),
            reason: entry.change().reason().map(str::to_owned),
            note,
            brief: entry.change().brief().to_owned(),
            changes: file.changes.len(),
            current,
            scope: file.scopes.get(current).cloned().flatten(),
            moved: file
                .changes
                .get(current)
                .and_then(|change| moved::change_words(change, &file.moved)),
            whitespace: whitespace::hidden_words(file.whitespace_hidden),
            selection: selection
                .filter(|range| range.path().as_ref() == file.path)
                .map(selection::words),
            selected: index == selected,
            file_before: self.listed_neighbour(index, false).is_some(),
            file_after: self.listed_neighbour(index, true).is_some(),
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
        })
    }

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

    fn settled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_none() {
            return;
        }
        let settled = self.scroll.settle(cx);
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
                self.note_end_seen(path, cx);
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
        if self.follows_scroll()
            && let Some(top) = settled.scrolled_to
        {
            self.follow_scroll(top, cx);
        }
    }

    fn note_end_seen(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(file) = shown.files.iter().find(|file| file.path == path) else {
            return;
        };
        if file.whitespace_hidden > 0 {
            return;
        }
        let Some(change) = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.file(&file.file).map(ChangeIdentity::of))
        else {
            return;
        };
        let newly_seen = self.ends_seen.insert(file.file.clone(), change).is_none();
        if newly_seen && self.collecting_automatically() {
            cx.notify();
        }
    }

    /// Automatic coverage in a continuous scroll: a file is marked once its end
    /// has been on screen and its last line has scrolled out of the top of the
    /// view, which is when another file is at the top.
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
            if !self.scroll.end_seen(&file.path) || file.whitespace_hidden > 0 {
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

    /// The workspace judges the ask it is given the same way; this keeps the
    /// change the region makes on the way there from landing in the review now
    /// on screen.
    fn drawn_for(&self, owner: Option<&ReviewKey>) -> bool {
        self.owner.as_ref() == owner
    }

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

    pub fn files_near_the_view(&self) -> Vec<FileId> {
        let mut files: Vec<FileId> = self.selected_file_id().into_iter().collect();
        for file in &self.near_view {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
        files
    }

    fn anchors_lines(&self) -> bool {
        self.follows_scroll() && self.layout() == Layout::Continuous
    }

    fn anchor_markers(&self, cx: &App) -> Vec<DiffGutterMarker> {
        if !self.anchors_lines() {
            return Vec::new();
        }
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let folding = Folding::of(self.diff.read(cx));
        let anchors_of = |files: std::ops::Range<usize>| {
            let mut markers = Vec::new();
            for index in files {
                let drawn = self.drawn.file(index, &shown.files[index], folding);
                markers.extend_from_slice(&drawn.anchors);
            }
            markers
        };
        let near = self.files_about_the_top(shown, cx).map(anchors_of);
        // The diff keeps a lane for its markers only while it has any.
        near.filter(|markers| !markers.is_empty())
            .unwrap_or_else(|| anchors_of(0..shown.files.len()))
    }

    /// The files one of which is at the top of the view. Only that one's
    /// anchors are ever read, and the diff takes in every marker it is given on
    /// every frame.
    ///
    /// The diff names the line at the top of each side. Where a jump has just
    /// landed on rows it has not drawn yet, that is the last line above them,
    /// and the file at the top is the next one with lines on show: files that
    /// are collapsed, have no text or are one fold may lie between.
    fn files_about_the_top(
        &self,
        shown: &ShownComparison,
        cx: &App,
    ) -> Option<std::ops::Range<usize>> {
        let diff = self.diff.read(cx);
        let tops = [DiffSide::Original, DiffSide::Modified].map(|side| {
            let line = diff.top_visible_line(side)?;
            self.scroll.index_of(line.path().as_ref())
        });
        let first = tops.into_iter().flatten().min()?;
        let last = tops.into_iter().flatten().max()?;
        let folding = Folding::of(diff);
        let has_lines = |index: &usize| {
            let file = &shown.files[*index];
            let drawn = self.drawn.file(*index, file, folding);
            !drawn.anchors.is_empty() && !self.scroll.is_collapsed(&file.path)
        };
        let count = shown.files.len();
        let end = (last + 1..count)
            .filter(has_lines)
            .nth(1)
            .map_or(count, |index| index + 1);
        Some(first.saturating_sub(1)..end)
    }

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

    fn automatic_rule_note(&self) -> Option<&'static str> {
        let file = self.selected_file_id()?;
        let path = self.selected_file_path()?;
        if !self.has_end_of_diff() {
            return Some("No diff end: mark it");
        }
        if self.hides_changes(&path) {
            return Some("Whitespace hidden: mark it");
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
                .px(proofread_theme::INSET)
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
        let list = list.children(waiting_row).children(
            composer.map(|composer| div().px(proofread_theme::INSET).py_2().child(composer)),
        );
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

    fn waiting_on(&self, place: &ComposerPlace) -> bool {
        self.waiting.contains(place)
    }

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
        let (save, suggest, discard, close) = (
            emit(DetailEvent::ComposerSave),
            emit(DetailEvent::ComposerSuggest),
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
            suggest: std::rc::Rc::new(move |_, cx| suggest(cx)),
            discard: std::rc::Rc::new(move |_, cx| discard(cx)),
            close: std::rc::Rc::new(move |_, cx| close(cx)),
        }
    }

    fn render_finding_menu(detail: Entity<Self>, owner: Option<ReviewKey>) -> impl IntoElement {
        Button::new("proofread-finding-menu")
            .outline()
            .flex_shrink_0()
            .icon(Icon::new(IconName::Plus))
            .dropdown_caret(true)
            .label("Finding")
            .accessibility_label("Finding")
            .tooltip(
                "Write a finding on the selected line (c), the file (Shift+C) or the whole change",
            )
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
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

    fn selected_no_text_summary(&self) -> Option<String> {
        let file = self.selected()?;
        let alone = self.layout() == Layout::Single;
        file.unsupported.clone().filter(|_| alone)
    }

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
            .text_size(proofread_theme::BODY)
            .text_color(theme.muted_foreground)
            .children(
                self.selected()
                    .map(|file| Self::render_selected_path(&file.path, "proofread-selected-path", cx)),
            )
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

    fn comparison(index: usize) -> ComparisonId {
        ComparisonId::new(format!("git/{index:040}"))
    }

    fn position(change: usize) -> DetailPosition {
        DetailPosition {
            file: Some(FileId::new(format!("git/file/{change}"))),
            path: Some(format!("src/{change}.rs")),
            change,
            header: false,
        }
    }

    fn file(path: &str, changes: usize) -> ShownFile {
        ShownFile {
            file: FileId::new(format!("git/file/{path}")),
            path: path.to_owned(),
            changes: (0..changes)
                .map(|index| {
                    ChangedLines::new(LineSpan::new(index + 1, 1), LineSpan::new(index + 1, 1))
                })
                .collect(),
            scopes: vec![None; changes],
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
        claim_landing(&mut landing);
        assert_eq!(
            landing.as_ref().map(|intent| intent.position.clone()),
            Some(position(1))
        );
        assert!(landing.as_ref().is_some_and(|intent| intent.claimed));

        claim_landing(&mut landing);
        assert!(landing.is_none());

        claim_landing(&mut landing);
        assert!(landing.is_none());
    }

    #[test]
    fn a_landing_at_a_path_names_that_path_and_the_first_change() {
        let position = DetailPosition::at_path("src/lib.rs");
        assert_eq!(position.file, None);
        assert_eq!(position.path.as_deref(), Some("src/lib.rs"));
        assert_eq!(position.change, 0);
    }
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

    fn two_reviews() -> (
        proofread_review_id::ReviewKey,
        proofread_review_id::ReviewKey,
    ) {
        (
            proofread_review_id::branch_draft_key("repo", "refs/heads/main", "refs/heads/topic"),
            proofread_review_id::branch_draft_key("repo", "refs/heads/main", "refs/heads/other"),
        )
    }

    /// Files named out of order; `read` says which have had their content read.
    fn read_so_far(read: &[bool]) -> Comparison {
        use proofread_comparison::{Content, FileSide, ReadLater, SideFacts, Snapshot, SnapshotId};
        let side = |number: usize, name: &str, read: bool| {
            let path = format!("{}.rs", (b'a' + (number * 5 % 7) as u8) as char);
            let content = if read {
                Content::text(format!("same\n{}", format!("{name}\n").repeat(number + 1)))
            } else {
                Content::unloaded_to_read_later(ReadLater::new(format!("/{path}/{name}"), None))
            };
            let facts = SideFacts::new().with_identity(format!("{path}/{name}"));
            FileSide::present_with(path, content, facts)
        };
        Comparison::new(
            ComparisonId::new("pull"),
            Snapshot::new(SnapshotId::new("base"), "Base"),
            Snapshot::new(SnapshotId::new("head"), "Head"),
            read.iter().enumerate().map(|(number, read)| {
                proofread_review::ChangedFile::new(
                    FileId::new(format!("file-{number}")),
                    if number == 3 {
                        FileSide::Missing
                    } else {
                        side(number, "old", *read)
                    },
                    side(number, "new", *read),
                )
            }),
        )
    }

    #[gpui_kit::test]
    fn filling_files_one_by_one_shows_what_showing_the_comparison_anew_does(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (filled, anew) = (drawn_sample(cx).detail, drawn_sample(cx).detail);
        let mut read = [false; 7];
        filled.update(cx, |detail, cx| detail.show(&read_so_far(&read), cx));
        for number in [4, 0, 3, 6, 1, 5, 2] {
            read[number] = true;
            let now = read_so_far(&read);
            filled.update(cx, |detail, cx| {
                let file = FileId::new(format!("file-{number}"));
                assert!(detail.fill_file(&now, &file, cx), "{number} is filled");
            });
            anew.update(cx, |detail, cx| detail.show(&now, cx));
            cx.update(|cx| {
                let (filled, anew) = (filled.read(cx), anew.read(cx));
                assert_eq!(filled.comparison(), anew.comparison());
                assert_eq!(filled.file_entries(), anew.file_entries());
                assert_eq!(filled.change_totals(), anew.change_totals());
                let drawn = |detail: &ReviewDetail| {
                    let documents: Vec<_> = detail
                        .diff
                        .read(cx)
                        .files()
                        .iter()
                        .map(|file| {
                            (
                                file.path().clone(),
                                file.status(),
                                file.additions(),
                                file.deletions(),
                                file.extended_headers().to_vec(),
                            )
                        })
                        .collect();
                    let files: Vec<_> = detail
                        .shown
                        .as_ref()
                        .expect("it is shown")
                        .files
                        .iter()
                        .map(|file| {
                            (
                                (&file.file, &file.path, &file.unsupported, &file.summary),
                                (&file.changes, &file.moved, &file.scopes, &file.lines),
                                (file.one_sided, file.whitespace_hidden),
                            )
                        })
                        .collect();
                    format!("{documents:?} {files:?}")
                };
                assert_eq!(drawn(filled), drawn(anew));
            });
        }
        assert!(
            cx.update(|cx| {
                let entries = filled.read(cx).file_entries();
                entries
                    .iter()
                    .all(|entry| *entry != entry.clone().with_lines(0, 0))
            }),
            "every file's lines are counted once it is read"
        );
    }

    #[gpui_kit::test]
    fn a_stale_allow_changes_neither_the_position_nor_what_the_host_is_told(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let drawn = drawn_sample(cx);
        let (detail, intents, asks) = (&drawn.detail, &drawn.intents, &drawn.asks);
        let (first, second) = two_paths(cx, detail);
        let (a, b) = two_reviews();

        cx.update(|cx| {
            detail.update(cx, |detail, cx| {
                detail.set_owner(Some(a.clone()));
                detail.choose_for_command(&first, cx);
            })
        });
        let intents_before = intents.get();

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

    #[gpui_kit::test]
    fn a_thread_card_drawn_for_another_review_asks_and_folds_in_its_own_name(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use proofread_review_discussion::ThreadId;

        let drawn = drawn_sample(cx);
        let (detail, asks) = (&drawn.detail, &drawn.asks);
        let (a, b) = two_reviews();
        cx.update(|cx| detail.update(cx, |detail, _| detail.set_owner(Some(a.clone()))));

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
