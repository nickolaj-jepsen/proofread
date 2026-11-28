//! The production Proofread window view.
//!
//! The window is a compact review workspace: a chrome band naming the current
//! context, a subordinate history pane, and a detail pane that receives the
//! surplus width. Opening the built-in sample review fills both panes, and an
//! approved plugin draws in one bounded band below that comparison. Nothing
//! here creates a repository or forge command that cannot work yet.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    command::{Command, CommandItem, CommandState},
    dialog::Dialog,
    empty::{
        Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant,
        EmptyTitle,
    },
    resizable::{ResizableState, h_resizable, resizable_panel},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, Render, Role,
    ScrollStrategy, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px, rems, size,
};
use proofread_extensions::{
    ComparisonToolSelection, ExtensionHost, ExtensionSources, GroupingState, PluginSlot,
};
use proofread_git::{
    BranchRequest, CommitDescription, ComparisonBase, ComparisonParent, HeadState, RefKind, RefTip,
    commit_comparison_id,
};
use proofread_git::{FILE_HISTORY_LIMIT, FileHistoryEntry, FileHistoryPage, FileHistoryPath};
use proofread_review::{
    BranchComparisonMode, Comparison, ComparisonId, FileId, GroupId, PinnedRevision, ReviewGroup,
    ReviewMetadata, ReviewSet, SourceProvenance,
};
use proofread_sample::{SampleCommit, SampleReview};

use crate::actions::ActionUi;
use crate::branch::{self, BranchReview};
use crate::close_guard::CloseGuard;
use crate::coverage::{Coverage, CoverageStore};
use crate::detail::{DetailPosition, ReviewDetail};
use crate::drafts::DraftStore;
use crate::files;
use crate::filters::FilterUi;
use crate::findings::Findings;
use crate::follow::{self, FollowOrigin, FollowScope};
use crate::groups::{self, GroupMemberSpec, GroupsSpec};
use crate::history;
use crate::identity;
use crate::local_git::{self, KnownRepository, LocalGit, LocalGitEvent, LocalRepositoryState};
use crate::publications::PublicationStore;
use crate::review_source::{self, ActiveSource, ReviewSection};
use crate::state::{SavedRepository, SavedReview, SavedWorkspace, SavedWorktree, StateStore};
use crate::tools;

mod analyzers;
mod commits;
mod coverage;
mod discussion;
mod file_filters;
mod finding_actions;
mod findings;
mod handoff;
mod publications;
mod pull_request;
mod reading;
mod resume;
mod revisions;
mod runs;
mod submission;
use crate::{
    APP_NAME, CheckoutBranch, ChooseWorktree, CloseDraft, CompareBranches,
    DETAIL_COMPARISON_MIN_HEIGHT, DETAIL_COMPARISON_SHARE, DETAIL_KEY_CONTEXT, DETAIL_MIN_WIDTH,
    FILES_KEY_CONTEXT, FILES_PANE_MIN_VIEWPORT, FollowFile, HISTORY_INITIAL_WIDTH,
    HISTORY_KEY_CONTEXT, HISTORY_MIN_WIDTH, InspectRef, LoadMoreHistory, MarkReviewedAndNext,
    OpenPullRequest, OpenRepository, ReturnToReview, SelectFirstCommit, SelectFirstGroup,
    SelectLastCommit, SelectLastGroup, SelectNextCommit, SelectNextGroup, SelectNextParent,
    SelectNextRefTip, SelectPreviousCommit, SelectPreviousGroup, SelectPreviousParent,
    SelectPreviousRefTip, ShowNextChange, ShowNextFile, ShowNextGroupMember, ShowPreviousChange,
    ShowPreviousFile, ShowPreviousGroupMember, TITLEBAR_COMPACT_BELOW, ToggleBranchMode,
    ToggleCoverage, ToggleDraft, ToggleReviewContext, UnmarkReviewed, WORKSPACE_KEY_CONTEXT,
    WriteComparisonFinding, WriteFileFinding, WriteLineFinding,
};
use crate::{CheckForNewRevisions, UpdateReview};
use crate::{FocusDiff, FocusFileList, GoToFile, ShowFirstFile, ShowLastFile, ToggleKeys};
use analyzers::AnalyzerUi;
use discussion::DiscussionState;
use findings::FindingEditor;
use handoff::HandoffUi;
use pull_request::{AccountDialog, PullRequestDialog};
use runs::RunsUi;
use submission::SubmissionState;

/// The workspace context shown while no review source is open.
/// What the checkout crumb says when the checkout folder carries the repository's
/// own name.
const THIS_CHECKOUT: &str = "this checkout";

const NO_REPOSITORY: &str = "No repository";

/// The one production action in an empty workspace.
const SAMPLE_ACTION: &str = "Open sample review";

/// Said in the title band when no per-user state directory can be determined.
const STATE_UNAVAILABLE_NOTICE: &str = "Your drafts, coverage and account will not be kept: \
this computer names no per-user folder for them";

/// The disclosure that separates the bundled sample from a real repository.
const SAMPLE_NOTICE: &str = "Sample data";

/// The disclosure that separates extension-supplied data from a repository.
const EXTENSION_NOTICE: &str = "Extension data";

/// The one command that reads a real repository.
const OPEN_REPOSITORY_ACTION: &str = "Open repository…";

/// Said by the repository picker when Compare was asked for with none open.
const COMPARE_NEEDS_REPOSITORY: &str =
    "Compare branches needs a repository. Open one here, then choose Compare… again.";

/// The task name of the pull-request entry point.
const OPEN_PULL_REQUEST_ACTION: &str = "Open pull request";

const HISTORY_PANE_TITLE: &str = "History";
const HISTORY_EMPTY_TITLE: &str = "No commits yet";
const HISTORY_EMPTY_DESCRIPTION: &str =
    "Open the sample review to explore the workspace with sample commits.";
/// The empty workspace's own copy: a repository is the first step for local
/// work, and the sample is a way to look around first.
const HISTORY_NO_SOURCE_DESCRIPTION: &str = "Open a repository (Ctrl+O) to review your own changes, or compare two of its branches. The sample review is a way to look around first.";

const DETAIL_PANE_TITLE: &str = "Details";
const DETAIL_EMPTY_TITLE: &str = "No commit selected";
const DETAIL_EMPTY_DESCRIPTION: &str =
    "Select a commit in History to review its message and changes.";

/// What the workspace's last local comparison attempt produced.
///
/// It is scoped to one commit and one baseline, and it records whether the
/// comparison on screen is that attempt's. A failure is an outcome too: nothing
/// is displayed, so the band must not present the comparison this attempt
/// replaced as if it were still the current one.
struct LocalOutcome {
    commit: ComparisonId,
    base: ComparisonBase,
    /// Whether the comparison on screen is this attempt's.
    shown: bool,
}

/// One commit picked in the follow scope, and the file to land on there.
///
/// The path is the name the followed file had at that commit, which is what the
/// commit's own comparison presents — the same file under the name it had then,
/// after an earlier rename.
#[derive(Clone)]
struct FollowTarget {
    commit: ComparisonId,
    path: String,
}

/// One group destination resolved against the active source.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    /// Repositories visited in this session, with the open-path field.
    Repository,
    /// The existing checkouts of the open repository.
    Worktree,
    /// Local branches and locally cached remote-tracking refs.
    Ref,
    /// The local branches this checkout can switch to.
    Checkout,
    /// The branch a review compares against: what the feature would merge into.
    BranchTarget,
    /// The branch a review is about: what is proposed.
    BranchFeature,
    /// A changed file of the comparison on screen.
    File,
    /// A plugin-provided filter of the changed-file list.
    Filter,
    /// The title bar's commands, when the window is too narrow for a button
    /// each.
    Commands,
    /// A plugin's action on one private finding.
    FindingAction,
}

impl PickerKind {
    fn title(self) -> &'static str {
        match self {
            Self::Repository => "Repository",
            Self::Worktree => "Worktree",
            Self::Ref => "Inspect ref",
            Self::Checkout => "Check out branch",
            Self::BranchTarget => "Compare branches: choose the target",
            Self::BranchFeature => "Compare branches: choose the feature",
            Self::File => "Go to file",
            Self::Filter => "Filter the changed files",
            Self::Commands => "Commands",
            Self::FindingAction => "Finding actions",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Repository => "Search visited repositories, or type a repository path",
            Self::Worktree => "Search existing worktrees",
            Self::Ref => "Search local branches and cached remote refs",
            Self::Checkout => "Search the local branches of this checkout",
            Self::BranchTarget => "Search for the target branch",
            Self::BranchFeature => "Search for the feature branch",
            Self::File => "Search the changed files by name or path",
            Self::Filter => "Search the file filters by name or plugin",
            Self::Commands => "Search the commands",
            Self::FindingAction => "Search the finding actions by name, plugin or finding",
        }
    }
}

/// Retain one standard picker interaction owner for its whole modal lifetime.
struct Picker {
    command: Entity<CommandState>,
    /// Why the picker was opened, when the reviewer asked for something else
    /// first: the picker says it, so nothing happens silently.
    reason: Option<&'static str>,
}

/// One destination a picker offers.
struct PickerRow {
    /// A stable identity derived from the destination, never a list position.
    id: String,
    /// The row's accessible name, which states the navigation it performs.
    label: String,
    /// Whether this destination is the context currently displayed.
    selected: bool,
    /// Why a listed checkout cannot be used, when the catalog said so.
    hint: Option<String>,
    choice: PickerChoice,
}

/// What choosing a row does. It navigates; it never checks anything out.
#[derive(Clone)]
enum PickerChoice {
    /// Open this repository (its last active checkout in this session).
    Repository(std::path::PathBuf),
    /// Open this existing worktree's review context.
    Worktree {
        path: std::path::PathBuf,
        name: String,
    },
    /// Inspect this ref's history; `None` returns to the default history.
    Ref(Option<proofread_git::RefTip>),
    /// Check this existing local branch out in the active checkout.
    Checkout(proofread_git::RefTip),
    /// Use this ref as the target of a branch comparison, then ask for the
    /// feature. It reads; it never checks anything out.
    BranchTarget(proofread_git::RefTip),
    /// Use this ref as the feature of a branch comparison and show it.
    BranchFeature(proofread_git::RefTip),
    /// Show this changed file of the comparison on screen.
    File { id: FileId, search: String },
    /// List only the files a plugin's filter keeps (`Some`), or every file.
    Filter(Option<String>),
    /// Run one of the title bar's commands.
    Command(TitleCommand),
    /// Ask a plugin's action about one finding.
    FindingAction {
        finding: proofread_review::FindingId,
        key: String,
    },
}

/// One source the reviewer can switch to.
struct SourceOption {
    id: String,
    label: String,
    selected: bool,
    kind: SourceKind,
}

#[derive(Clone, PartialEq, Eq)]
enum SourceKind {
    Repository,
    Sample,
    Forge(String),
}

/// The title bar's commands, as the narrow window's chooser lists them.
#[derive(Clone, PartialEq, Eq)]
enum TitleCommand {
    Source(SourceKind),
    OpenPullRequest,
    OpenSample,
    CompareBranches,
    CheckoutBranch,
}

struct ResolvedGroupMember {
    comparison: ComparisonId,
    file: Option<FileId>,
    label: String,
}

/// A fingerprint of one review, so the grouping provider is asked again only
/// when the source or its comparisons actually change.
fn groups_fingerprint(
    source: &proofread_review::ReviewSource,
    comparisons: &[Comparison],
) -> String {
    let mut fingerprint = source.id().as_str().to_owned();
    for comparison in comparisons {
        fingerprint.push('|');
        fingerprint.push_str(comparison.id().as_str());
        fingerprint.push(':');
        fingerprint.push_str(comparison.original().id().as_str());
        fingerprint.push('>');
        fingerprint.push_str(comparison.modified().id().as_str());
    }
    fingerprint
}

/// The application's root view.
///
/// It composes, rather than owns, the review: the active source and selected
/// comparison are workspace state, the commit list is a region of it, and the
/// retained Diff state belongs to [`ReviewDetail`]. It also composes the
/// extension host without owning its runtime; an approved plugin view is one
/// bounded region of the detail pane.
pub struct Proofread {
    /// The retained divider position and pane sizes of the workspace split.
    split: Entity<ResizableState>,
    split_viewport_width: Pixels,
    _bounds_subscription: Subscription,
    /// The whole workspace: the keyboard is inside it, or it is in a dialog.
    root_focus: FocusHandle,
    /// Whether the last frame found the keyboard outside the workspace.
    focus_outside_seen: bool,
    /// Keyboard ownership of the history pane.
    history_focus: FocusHandle,
    /// Keyboard ownership of the detail pane.
    detail_focus: FocusHandle,
    /// The comparison detail region and its retained Diff state.
    detail: Entity<ReviewDetail>,
    /// The reviewer's private draft of the review on screen, and what its last
    /// change said. It is local to this device and never sent.
    findings: Findings,
    /// The reviewer's private coverage marks of the review on screen and the
    /// coverage mode. Local to this device and never sent.
    coverage: Coverage,
    /// The finding editor, while one is open.
    finding_editor: Option<FindingEditor>,
    /// Keyboard ownership of the private draft panel.
    draft_focus: FocusHandle,
    /// The pull request's GitHub discussion, and the replies being written to
    /// it. Shared threads are kept apart from the private draft above.
    discussion: DiscussionState,
    /// Keyboard ownership of the reply confirmation.
    reply_focus: FocusHandle,
    /// Takes what the host learned about a reply in flight.
    _reply_observer: Subscription,
    /// The review being submitted to GitHub: the verdict chosen, the dialog,
    /// and what GitHub last accepted.
    submission: SubmissionState,
    /// Keyboard ownership of the preview that precedes a submission.
    submit_focus: FocusHandle,
    /// Takes what the host learned about a review in flight.
    _submit_observer: Subscription,
    /// The agent handoff: its dialog and what the last copy or save said.
    handoff: HandoffUi,
    /// The plugin file filter on the changed-file list, and what was said of it.
    file_filter: FilterUi,
    _filter_observer: Subscription,
    /// The plugin finding action being asked about, if one is.
    action: ActionUi,
    _action_observer: Subscription,
    /// Takes what the format learned about the handoff in preparation.
    _handoff_observer: Subscription,
    /// The trusted analyzers running on the review, and what the last said.
    analyzers: AnalyzerUi,
    /// The dialog that inspects and undoes plugin runs.
    runs: RunsUi,
    /// Takes the runs the host learned have ended.
    _analyzer_observer: Subscription,
    /// What the detail region asks for about findings.
    _detail_subscription: Subscription,
    /// Where the reviewer is reading is written as it moves.
    _detail_observer: Subscription,
    /// The opened built-in sample, retained while another source is shown.
    sample: Option<SampleReview>,
    /// The source the workspace is showing; `None` before one is opened.
    active: Option<ActiveSource>,
    /// The persistent selected comparison, by its stable identity.
    selected: Option<ComparisonId>,
    /// Extension lifecycle and approval state.
    extensions: Entity<ExtensionHost>,
    /// The bounded region an approved plugin view draws in.
    plugin_slot: Entity<PluginSlot>,
    /// The root re-renders when the host's forge providers or reviews change.
    _extensions_subscription: Subscription,
    /// Keyboard ownership of the review outline.
    groups_focus: FocusHandle,
    /// The review group the user selected, by its stable identity.
    selected_group: Option<GroupId>,
    /// Which of that group's ordered destinations is shown. Only navigation
    /// uses this position; the destination itself is always resolved by
    /// comparison, snapshot, and file identity.
    group_member: usize,
    /// A group whose reference no longer resolves, with the outcome.
    group_problem: Option<String>,
    /// The review the grouping provider was last asked about, so a host
    /// notification that changed nothing about the review does not re-request
    /// groups.
    observed_groups_for: Option<String>,
    /// The provider whose review's plugin work was dropped when the provider
    /// was turned off, so one unload drops it once.
    comparison_work_dropped_for: Option<String>,
    /// The local-repository capability: what is open and what is being read.
    local: Entity<LocalGit>,
    /// The searchable picker that is open, if one is.
    picker: Option<Picker>,
    /// The "Open pull request" dialog, while it is open.
    pull_request: Option<PullRequestDialog>,
    /// The "Connect account" dialog, while it is open.
    account: Option<AccountDialog>,
    /// The history list's retained scroll position. The virtualized list renders
    /// only the rows in view, so keyboard selection must be able to scroll to a
    /// row that does not exist yet.
    history_scroll: VirtualListScrollHandle,
    /// The changed-file list's retained scroll position: the same need as the
    /// history list's, for the list that is the navigator of a branch review.
    files_scroll: VirtualListScrollHandle,
    /// The file row the list was last scrolled to. The selection can move from
    /// the list, the diff's own commands or the picker, so the list reveals the
    /// selected row whenever it differs from this, and leaves the reviewer's own
    /// scrolling alone otherwise.
    files_revealed: std::cell::Cell<Option<usize>>,
    /// Whether the pull request's description is shown under its band. It is
    /// within reach, not part of the default view.
    description_open: bool,
    /// The commits of the pull request whose details are open.
    commits_expanded: std::collections::BTreeSet<String>,
    /// The reference the reviewer explicitly asked to inspect.
    ///
    /// Inspection is an intent, not an inference: a clone whose `origin/main`
    /// and `main` name one commit would otherwise look like an inspected remote
    /// ref the moment the repository opened. Only ref-tip navigation sets this,
    /// and any ordinary commit selection clears it.
    inspected_ref: Option<RefTip>,
    /// A ref tip the user asked for whose row has not been read yet. Further
    /// pages are read until it arrives, so navigating to a cached ref never
    /// selects a different commit instead.
    pending_ref_tip: Option<RefTip>,
    /// What the history region last refused to do, if it refused anything.
    history_notice: Option<String>,
    /// The words last said about the lines selected for a finding, so a later
    /// change of the selection can restate exactly those words and no other
    /// notice.
    selection_hint: Option<String>,
    /// The selected commit's own facts, so its band is shown even while its
    /// comparison is being prepared or after one failed.
    local_description: Option<CommitDescription>,
    /// The file whose history is in scope, with the answer read so far.
    ///
    /// `None` is the ordinary history: the repository's own commits. `Some`
    /// narrows the history pane to the commits that touched one file and
    /// remembers where the reviewer left the review, so leaving the scope is a
    /// return to that position rather than a fresh selection.
    follow: Option<FollowScope>,
    /// The read the scope is waiting for. Every request gets a new value, so an
    /// answer that arrives after the reviewer left the scope, opened another
    /// file, or opened another repository is dropped instead of displayed.
    follow_request: u64,
    follow_task: Option<Task<()>>,
    /// The scope's retained scroll position, so keyboard selection can reveal a
    /// row the virtualized list has not built yet.
    follow_scroll: VirtualListScrollHandle,
    /// A commit the reviewer picked in the scope whose comparison is not part of
    /// the history read yet. Pages are read on until it arrives, so a followed
    /// row never selects a different commit than the one it names.
    pending_follow: Option<FollowTarget>,
    /// The picked row whose comparison is being read right now.
    ///
    /// It is the one presentation the scope asked to land on a named file, so
    /// the scope checks exactly that answer instead of every comparison that
    /// happens to arrive while it is open.
    follow_landing: Option<FollowTarget>,
    /// What the last comparison attempt for the selected commit produced.
    local_outcome: Option<LocalOutcome>,
    /// The branch comparison on screen, when the reviewer is reading a branch
    /// rather than a commit. Its pinned revisions, not any branch name, say
    /// what is shown.
    branch: Option<BranchReview>,
    /// The target the reviewer chose while the feature is still to be chosen.
    branch_target: Option<RefTip>,
    /// The commit that was selected when the branch review began, so closing
    /// the review returns to it.
    before_branch: Option<ComparisonId>,
    /// The repository identity the workspace last entered, so a late history
    /// page for an already-shown repository does not re-enter its source.
    observed_repository: Option<String>,
    /// The local capability's changes: an open, a page, or a prepared commit.
    _local_subscription: Subscription,
    /// Where this application keeps its own workspace state, when it keeps any.
    ///
    /// A store is composition, not a mode: the desktop bootstrap supplies the
    /// standard per-user location, a test root supplies a temporary one, and an
    /// embedding that wants no persistence supplies none. Everything else about
    /// the window is the same either way.
    state_store: Option<StateStore>,
    /// The host names no per-user state directory: private work is held in
    /// memory only, and the title band says so.
    state_unavailable: bool,
    /// The history width the reviewer last chose, in rems, exactly as saved.
    ///
    /// It is the reviewer's decision, not this window's: a restored width that
    /// had to be clamped to a smaller window leaves it alone, so the next run in
    /// a comfortable window brings the chosen proportion back.
    saved_history_width_rem: Option<f32>,
    /// The width the history pane starts from in this window, in rems.
    history_width_rem: f32,
    /// The repository + checkout identity last written to the store, so a page
    /// of history arriving for the same context is not a new visit.
    committed_context: Option<String>,
    /// The newest state waiting for the write that is in flight.
    pending_state: Option<SavedWorkspace>,
    /// The one writer: writes are serialized so an older snapshot can never
    /// replace a newer one on disk.
    state_write: Option<Task<()>>,
    /// The window's one normal-close guard, once the composition installed it.
    ///
    /// It is shared with the platform callback and with every other participant,
    /// so this workspace's writer can complete a close the guard deferred
    /// without replacing the callback a later owner (a native checkout write)
    /// also contributes to.
    close_guard: Option<CloseGuard>,
    /// The review a previous run was reading, while it is being brought back or
    /// cannot be: its notice, retry and draft live here until the review is on
    /// screen again or the reviewer leaves it.
    resume: Option<resume::Resume>,
    /// The review the state file says is open, so a write is made only when the
    /// review, its mode, its file or its change really moved.
    committed_review: Option<SavedReview>,
    /// Whether the checkout that is being reopened must leave a resumed pull
    /// request on screen when it arrives.
    keep_forge_through_restore: bool,
    /// What the workspace knows about the review being behind its source.
    revisions: crate::revisions::Revisions,
    /// The update that was asked for and has not been applied yet.
    pending_update: Option<revisions::PendingUpdate>,
    /// How many slow-clock ticks have passed.
    revision_ticks: u32,
    /// The slow clock that looks for newer revisions.
    _revision_clock: Task<()>,
    /// Looks again when the window is activated.
    _activation: Subscription,
}

impl Proofread {
    /// Create the root view with the production extension locations.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_sources(ExtensionSources::from_environment(), window, cx)
    }

    /// Create the root view with explicit extension sources.
    ///
    /// This is the composition seam [`crate::open_with`] uses; the window, the
    /// review, and the extension host are the production ones either way.
    pub(crate) fn with_sources(
        sources: ExtensionSources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_sources_and_state(sources, None, window, cx)
    }

    /// Create the root view with explicit extension sources and workspace state.
    ///
    /// This is the composition seam [`crate::open_with_state`] uses.
    pub(crate) fn with_sources_and_state(
        sources: ExtensionSources,
        state: Option<StateStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root_focus = cx.focus_handle();
        let history_focus = cx.focus_handle().tab_stop(true);
        let detail_focus = cx.focus_handle().tab_stop(true);
        let groups_focus = cx.focus_handle().tab_stop(true);
        // Reviewing starts in the history list; the focus must be owned
        // explicitly rather than left to whichever control happens to exist.
        history_focus.focus(window, cx);
        let extensions = cx.new(|cx| ExtensionHost::new(sources, cx));
        // First-party plugins shipped with the application load without an
        // approval prompt; everything the user installed waits for approval.
        extensions.update(cx, |host, cx| host.load_bundled(window, cx));
        let plugin_slot = cx.new(|cx| PluginSlot::new(extensions.clone(), cx));
        // One tool set is shared with the background executor: the local
        // repository prepares its comparisons there through the same contract
        // the sample review uses on the UI thread.
        let tools = std::sync::Arc::new(tools::comparison_tools());
        let detail = {
            let extensions = extensions.clone();
            let tools = std::sync::Arc::clone(&tools);
            cx.new(|cx| ReviewDetail::new(extensions, tools, cx))
        };
        let detail_subscription = cx.subscribe_in(&detail, window, |this, _, event, window, cx| {
            this.on_detail_event(event, window, cx);
        });
        let detail_observer = cx.observe(&detail, |this, _, cx| {
            this.note_review(cx);
            this.advance_file_filter(cx);
            this.read_shown_forge_file(cx);
        });
        let draft_focus = cx.focus_handle().tab_stop(true);
        let reply_focus = cx.focus_handle().tab_stop(true);
        let submit_focus = cx.focus_handle().tab_stop(true);
        let local = cx.new(|cx| LocalGit::new(tools, cx));
        // Owners may have to finish something before this window goes away: a
        // checkout that has started writing a repository must not lose the window
        // it belongs to, and the workspace state this reviewer just changed must
        // reach disk. The normal close is the one close an application can
        // intercept, so both are participants in the window's single close guard
        // — asked together, never as a second callback that would replace the
        // first. Each states its own reason in its own region instead of the
        // close happening silently. A third waits only for words still being
        // typed in a finding's editor, which no write has saved yet.
        let closing_local = local.downgrade();
        let state_owner = cx.entity().downgrade();
        let editor_owner = cx.entity().downgrade();
        let close_guard = crate::close_guard::install(
            window,
            vec![
                Box::new(move |cx: &mut App| {
                    closing_local
                        .update(cx, |local, cx| local.close_blocked_by_owned_operation(cx))
                        .unwrap_or(false)
                }),
                Box::new(move |cx: &mut App| {
                    !state_owner
                        .update(cx, |view, cx| view.state_flushed(cx))
                        .unwrap_or(true)
                }),
                // Words still being typed in the finding editor are the one
                // thing a close would lose: a saved draft is already on disk.
                Box::new(move |cx: &mut App| {
                    editor_owner
                        .update(cx, |view, cx| view.finding_text_blocks_close(cx))
                        .unwrap_or(false)
                }),
            ],
            cx,
        );
        // The chrome's source selector and the history list both read the
        // host, so the root observes it: a declared provider, an arriving
        // review set, and an unload are all visible without another event.
        // A host change can replace the outline's data (a load, an unload, a
        // forge answer), so the refusal about the previous outline no longer
        // holds and the active review's groups are re-offered if it changed.
        let subscription = cx.observe(&extensions, |this, _, cx| {
            this.group_problem = None;
            this.drop_review_of_unloaded_provider(cx);
            this.advance_forge_resume(cx);
            this.show_opened_review(cx);
            this.show_forge_file_content(cx);
            this.advance_forge_revisions(cx);
            this.advance_forge_update(cx);
            this.note_review(cx);
            this.sync_review_groups(cx);
            cx.notify();
        });
        // What GitHub answered to a reply becomes what the thread says, and the
        // editor that asked closes or shows why not.
        let reply_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.advance_reply(window, cx);
        });
        let submit_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.advance_submission(window, cx);
        });
        let handoff_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.advance_handoff(window, cx);
        });
        let action_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.advance_finding_action(window, cx);
        });
        let filter_observer = cx.observe(&extensions, |this, _, cx| {
            this.advance_file_filter(cx);
        });
        let analyzer_observer = cx.observe(&extensions, |this, _, cx| {
            this.advance_analyses(cx);
        });
        let local_subscription = cx.subscribe(&local, |this, _, event, cx| {
            this.on_local_event(event.clone(), cx);
            this.note_review(cx);
        });
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            let width = window.viewport_size().width;
            if width == this.split_viewport_width {
                return;
            }
            this.split_viewport_width = width;
            // Kit retains measured panel sizes, including a first-frame clamp.
            // A compositor's later configure must fit the CURRENT preference,
            // not keep that temporary clamp. Only geometry is reseeded; all
            // pane content and focus entities stay retained. An active drag
            // owns its state and is never replaced by a window notification.
            if !this.split.read(cx).is_resizing() {
                this.split = cx.new(|_| ResizableState::default());
                cx.notify();
            }
        });
        // A review is pinned, so a branch or pull request that moves is noticed
        // here and announced, never applied.
        let revision_clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(revisions::LOCAL_CHECK_INTERVAL)
                    .await;
                if this
                    .update(cx, |this, cx| this.on_revision_tick(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_for_revisions(false, cx);
            }
        });
        // A confirmed review is written down before its request leaves, so an
        // answer that never arrives still leaves a record of the attempt.
        let journal = crate::publications::Journal::default();
        extensions.update(cx, |host, _| {
            let journal = journal.clone();
            host.set_submission_journal(Some(Rc::new(move |attempt| journal.record(attempt))));
        });
        let mut this = Self {
            split: cx.new(|_| ResizableState::default()),
            split_viewport_width: window.viewport_size().width,
            _bounds_subscription: bounds_subscription,
            root_focus,
            focus_outside_seen: false,
            history_focus,
            detail_focus,
            detail,
            findings: Findings::with_store(None, journal),
            coverage: Coverage::default(),
            finding_editor: None,
            draft_focus,
            discussion: DiscussionState::default(),
            reply_focus,
            _reply_observer: reply_observer,
            submission: SubmissionState::default(),
            submit_focus,
            _submit_observer: submit_observer,
            handoff: HandoffUi::default(),
            _handoff_observer: handoff_observer,
            file_filter: FilterUi::default(),
            _filter_observer: filter_observer,
            action: ActionUi::default(),
            _action_observer: action_observer,
            analyzers: AnalyzerUi::new(),
            runs: RunsUi::new(),
            _analyzer_observer: analyzer_observer,
            _detail_subscription: detail_subscription,
            _detail_observer: detail_observer,
            sample: None,
            active: None,
            selected: None,
            branch: None,
            branch_target: None,
            before_branch: None,
            extensions,
            plugin_slot,
            _extensions_subscription: subscription,
            groups_focus,
            selected_group: None,
            group_member: 0,
            group_problem: None,
            observed_groups_for: None,
            comparison_work_dropped_for: None,
            local,
            picker: None,
            pull_request: None,
            account: None,
            history_scroll: VirtualListScrollHandle::new(),
            files_scroll: VirtualListScrollHandle::new(),
            files_revealed: std::cell::Cell::new(None),
            description_open: false,
            commits_expanded: std::collections::BTreeSet::new(),
            inspected_ref: None,
            pending_ref_tip: None,
            history_notice: None,
            selection_hint: None,
            local_description: None,
            local_outcome: None,
            observed_repository: None,
            follow: None,
            follow_request: 0,
            follow_task: None,
            follow_scroll: VirtualListScrollHandle::new(),
            pending_follow: None,
            follow_landing: None,
            _local_subscription: local_subscription,
            state_store: None,
            state_unavailable: false,
            saved_history_width_rem: None,
            history_width_rem: HISTORY_INITIAL_WIDTH.0,
            committed_context: None,
            pending_state: None,
            state_write: None,
            close_guard: Some(close_guard),
            resume: None,
            committed_review: None,
            keep_forge_through_restore: false,
            revisions: crate::revisions::Revisions::default(),
            pending_update: None,
            revision_ticks: 0,
            _revision_clock: revision_clock,
            _activation: activation,
        };
        // Applied before the first frame, so a saved width can never arrive late
        // and overwrite a layout the reviewer has already chosen here.
        this.resume(state, cx);
        this
    }

    /// Record that this host has nowhere to keep private work.
    pub(crate) fn mark_state_unavailable(&mut self, cx: &mut Context<Self>) {
        self.state_unavailable = true;
        cx.notify();
    }

    /// Adopt the workspace state a previous run committed.
    ///
    /// The file is read here, bounded, before the window draws or accepts input.
    /// Visited repositories only seed the picker; the saved checkout is reopened
    /// through the ordinary `open` path, so its actual branch, worktree, and
    /// history are read again and any later choice by the reviewer supersedes it
    /// exactly as it would supersede an interactive open.
    fn resume(&mut self, state: Option<StateStore>, cx: &mut Context<Self>) {
        let Some(store) = state else {
            return;
        };
        let saved = store.load();
        // Private drafts live beside the workspace state, one file per review.
        let journal = self.findings.ledger().journal().clone();
        journal.set_store(Some(PublicationStore::beside(&store)));
        self.findings = Findings::with_store(Some(DraftStore::beside(&store)), journal);
        self.discussion = DiscussionState::with_store(Some(DraftStore::beside(&store)));
        self.coverage = Coverage::with_store(Some(CoverageStore::beside(&store)));
        self.state_store = Some(store);
        let recents: Vec<KnownRepository> = saved
            .recents()
            .iter()
            .map(|entry| {
                KnownRepository::new(
                    entry.repository().to_owned(),
                    entry.name().to_owned(),
                    entry.worktree().to_path_buf(),
                )
            })
            .collect();
        self.local
            .update(cx, |local, _| local.seed_repositories(recents));
        if let Some(width) = saved.history_width_rem() {
            self.saved_history_width_rem = Some(width);
            self.history_width_rem = width;
        }
        if let Some(review) = saved.review().cloned() {
            self.begin_resume(
                review,
                saved.active_worktree().map(std::path::Path::to_path_buf),
                cx,
            );
        }
        if let Some(worktree) = saved.active_worktree().map(std::path::Path::to_path_buf) {
            // Reopening the context the file already records is not a new
            // visit: only a context that differs from the saved one is written.
            self.committed_context = saved
                .active_repository()
                .map(|repository| format!("{repository}|{}", worktree.display()));
            self.local.update(cx, |local, cx| local.open(worktree, cx));
        }
    }

    /// Fit a restored history width to this window's current constraints.
    ///
    /// Geometry is expressed in rems, so the interface scale is part of it: the
    /// same saved width means the same proportion at any zoom, while a window
    /// too narrow for it gives the detail pane its own minimum instead of
    /// restoring a layout whose panes cannot both be reached.
    // The restored width is not fitted by mutating state during a draw. The
    // effective width is derived from what this frame's window allows and used
    // only as the panel's starting basis; the reviewer's own choice in rems stays
    // untouched, so a clamped window cannot overwrite it.
    fn effective_history_width(&self, window: &Window) -> Rems {
        let rem = window.rem_size().as_f32();
        let available = window.viewport_size().width.as_f32();
        if rem <= 0. || available <= 0. {
            return rems(self.history_width_rem);
        }
        let min = HISTORY_MIN_WIDTH.0 * rem;
        let max = (available - DETAIL_MIN_WIDTH.0 * rem).max(min);
        let wanted = self.history_width_rem * rem;
        rems(wanted.clamp(min, max) / rem)
    }

    /// Record a divider position the reviewer chose with the pointer.
    ///
    /// This is the layout's commit point: dragging is user control, so the new
    /// width replaces the saved one and is written. A width that a small window
    /// forced on a restored layout never passes through here.
    fn commit_pane_width(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) {
        let rem = window.rem_size().as_f32();
        if rem <= 0. {
            return;
        }
        let width_rem = width.as_f32() / rem;
        if !width_rem.is_finite() || width_rem <= 0. {
            return;
        }
        self.saved_history_width_rem = Some(width_rem);
        self.history_width_rem = width_rem;
        self.persist_workspace(cx);
    }

    /// Remember the repository context this workspace has committed to.
    ///
    /// A context the workspace merely attempted is not one: the summary is read
    /// from the open repository, so a refused path, an abandoned open, or a
    /// rejected worktree never reaches the store.
    fn note_committed_context(&mut self, cx: &mut Context<Self>) {
        let Some(summary) = self.local.read(cx).summary() else {
            return;
        };
        let key = format!("{}|{}", summary.id(), summary.path().display());
        if self.committed_context.as_deref() == Some(key.as_str()) {
            return;
        }
        self.committed_context = Some(key);
        self.persist_workspace(cx);
    }

    /// Write what this workspace has committed to.
    ///
    /// Only a settled navigation and a finished drag reach here. Writes are
    /// serialized through one owner: while a write is in flight the newest
    /// snapshot waits, and only the newest is written next, so a slower older
    /// write can never replace a newer layout or context on disk.
    fn persist_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.state_store.clone() else {
            return;
        };
        self.pending_state = Some(self.workspace_state(cx));
        if self.state_write.is_none() {
            self.start_write(store, cx);
        }
    }

    /// The durable model of this workspace, as the store reads it back.
    fn workspace_state(&self, cx: &App) -> SavedWorkspace {
        let local = self.local.read(cx);
        let recents: Vec<SavedRepository> = local
            .repositories()
            .iter()
            .map(|entry| {
                SavedRepository::new(
                    entry.repository().to_owned(),
                    entry.name().to_owned(),
                    entry.path().to_path_buf(),
                )
            })
            .collect();
        let active = local.summary().map(|summary| {
            SavedWorktree::new(
                summary.id().as_str().to_owned(),
                summary.path().to_path_buf(),
            )
        });
        SavedWorkspace::new(recents, active, self.saved_history_width_rem)
            .with_review(self.committed_review.clone())
    }

    /// Whether the workspace state the reviewer just changed is on disk.
    ///
    /// This is what a normal close waits for, and asking it is also the moment
    /// to start a write that was queued but not begun, so a close can never wait
    /// for a write nothing started. A failed write answers `true`: the window
    /// must not be held open forever by a disk that will not take the file, and
    /// the state already on disk stays valid because the replacement is atomic.
    pub(crate) fn state_flushed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_state.is_some()
            && self.state_write.is_none()
            && let Some(store) = self.state_store.clone()
        {
            self.start_write(store, cx);
        }
        self.pending_state.is_none() && self.state_write.is_none()
    }

    /// Write the newest pending state on the background executor.
    fn start_write(&mut self, store: StateStore, cx: &mut Context<Self>) {
        let Some(saved) = self.pending_state.take() else {
            return;
        };
        self.state_write = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_spawn(async move { store.save(&saved) }).await;
            this.update(cx, |this, cx| this.finish_write(outcome, cx))
                .ok();
        }));
    }

    /// Release the writer, and write anything that arrived while it ran.
    ///
    /// A write that failed is not a review problem: the previous state is still
    /// intact and readable, and the next committed change tries again.
    fn finish_write(&mut self, _outcome: std::io::Result<()>, cx: &mut Context<Self>) {
        self.state_write = None;
        if self.pending_state.is_some()
            && let Some(store) = self.state_store.clone()
        {
            // A newer snapshot arrived while this write ran; it is the one that
            // counts, and the close keeps waiting for it.
            self.start_write(store, cx);
            return;
        }
        self.complete_deferred_close(cx);
    }

    /// Complete a normal close this workspace deferred, now that its state is
    /// written.
    ///
    /// The guard is asked in full again — another owner may still be busy — and
    /// only a close that passes removes the window, so the reviewer's request is
    /// honoured without a second click and without pre-empting someone else's
    /// work. The removal runs after this update releases the view.
    fn complete_deferred_close(&mut self, cx: &mut Context<Self>) {
        let Some(guard) = self.close_guard.clone() else {
            return;
        };
        if !guard.deferred() {
            return;
        }
        // Completed after this update releases the view, so the guard can ask
        // every participant (this workspace included) in full.
        cx.defer(move |cx| guard.complete(cx));
    }

    /// The composed extension host, for callers that need its lifecycle state.
    pub fn extensions(&self) -> &Entity<ExtensionHost> {
        &self.extensions
    }

    /// Open the built-in sample review and select its first commit.
    ///
    /// The sample is bundled data, and its source provenance makes the chrome
    /// say so; this never claims a repository was opened. Opening it again
    /// after another source is the built-in recovery path.
    fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = {
            let review = self.sample.get_or_insert_with(SampleReview::new);
            review
                .commits()
                .first()
                .map(|commit| commit.comparison().id().clone())
        };
        self.enter_source(ActiveSource::Sample, Some(window), cx);
        match first {
            Some(id) => self.select_comparison(id, cx),
            None => cx.notify(),
        }
    }

    /// Switch the workspace to the built-in sample source.
    fn select_sample_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Sample) {
            return;
        }
        self.open_sample(window, cx);
    }

    /// Switch the workspace back to the repository it has open.
    fn select_repository_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Local) {
            return;
        }
        self.enter_source(ActiveSource::Local, Some(window), cx);
        if self.selected.is_none()
            && let Some(first) = self.comparison_order(cx).into_iter().next()
        {
            self.select_comparison(first, cx);
        }
    }

    /// Show the review a reviewer asked to open as soon as it arrives.
    ///
    /// Opening an address names exactly one review, so its comparison is the
    /// thing to read: nothing is left to pick. A source the reviewer browses
    /// keeps its list until they choose.
    /// Drop the plugin work that described a review whose provider was turned
    /// off.
    ///
    /// The history pane already says the provider is gone and no review is
    /// shown. A viewer's result for that review must go with it, or a result
    /// for a review nobody can see would stay on screen. Only plugin work is
    /// discarded: the draft is a file on disk and is not touched, and loading
    /// the plugin again and opening the pull request again brings it back.
    fn drop_review_of_unloaded_provider(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveSource::Forge { provider }) = self.active.clone() else {
            return;
        };
        if self.selected.is_none() {
            return;
        }
        let declared = self
            .extensions
            .read(cx)
            .forge_providers()
            .iter()
            .any(|entry| entry.id() == provider);
        if declared {
            self.comparison_work_dropped_for = None;
            return;
        }
        if self.comparison_work_dropped_for.as_ref() == Some(&provider) {
            return;
        }
        self.comparison_work_dropped_for = Some(provider);
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
    }

    fn show_opened_review(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) || self.selected.is_some() {
            return;
        }
        let opened = {
            let host = self.extensions.read(cx);
            host.forge_is_opening() && host.forge_reviews().is_some()
        };
        if opened && let Some(first) = self.comparison_order(cx).into_iter().next() {
            // A pull request being resumed is shown only at the revisions that
            // were read; the place is chosen before the comparison is presented.
            if !self.accept_resumed_review(cx) {
                return;
            }
            self.select_comparison(first, cx);
            self.finish_forge_resume(cx);
            self.note_review(cx);
        }
    }

    /// Read the content of the file the reviewer has opened, when the pull
    /// request's provider listed it without its content.
    ///
    /// A pull request of many files lists every file and leaves each side to be
    /// read when its file is opened, so opening the pull request does not take
    /// two reads per file. The host asks nothing for a file with nothing left to
    /// read, nor again for one it is already reading or could not read.
    fn read_shown_forge_file(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) {
            return;
        }
        let waiting = {
            let detail = self.detail.read(cx);
            let (Some(comparison), Some(file)) = (detail.comparison(), detail.selected_file_id())
            else {
                return;
            };
            comparison
                .file(&file)
                .is_some_and(|changed| {
                    [changed.original(), changed.modified()]
                        .into_iter()
                        .any(|side| {
                            side.version()
                                .and_then(|version| version.content().as_unloaded())
                                .is_some_and(|unloaded| unloaded.later().is_some())
                        })
                })
                .then(|| (comparison.id().clone(), file))
        };
        if let Some((comparison, file)) = waiting {
            self.extensions.update(cx, |host, cx| {
                host.load_forge_file(&comparison, &file, cx);
            });
        }
    }

    /// Show the content the host has read since the comparison on screen was
    /// presented.
    ///
    /// The host holds the opened review and fills a file's content into it when
    /// the read finishes. The comparison on screen is then the same comparison
    /// with less loaded, so it is presented again where the reviewer is: the same
    /// file, the same change, and a visit to the file goes on.
    fn show_forge_file_content(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) {
            return;
        }
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let Some(current) = self.comparison_for(&selected, cx) else {
            return;
        };
        let (shown, position) = {
            let detail = self.detail.read(cx);
            (detail.comparison().cloned(), detail.position())
        };
        let Some(shown) = shown else {
            return;
        };
        if shown.id() != current.id() || shown == current {
            return;
        }
        self.detail.update(cx, |detail, cx| {
            if let Some(position) = position {
                detail.land_next_on(position);
            }
            detail.carry_visit_into(&current);
            detail.show(&current, cx);
        });
    }

    /// Switch the workspace to a forge provider the loaded plugin declared.
    ///
    /// Selecting the source asks the plugin for its reviews through the forge
    /// bridge. The previous source's comparison, and the plugin work that
    /// belonged to it, is discarded first: an answer for another comparison
    /// may not stay live under this one.
    fn select_forge_source(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        let declared = self
            .extensions
            .read(cx)
            .forge_providers()
            .iter()
            .any(|entry| entry.id() == provider);
        if !declared {
            return;
        }
        self.enter_source(
            ActiveSource::Forge {
                provider: provider.to_owned(),
            },
            Some(window),
            cx,
        );
        self.extensions
            .update(cx, |host, cx| host.request_forge_reviews(provider, cx));
        cx.notify();
    }

    /// Display `source`, clearing the comparison the previous one showed.
    fn enter_source(
        &mut self,
        source: ActiveSource,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if source != ActiveSource::Local {
            self.local_description = None;
            self.local_outcome = None;
            self.local.update(cx, |local, cx| local.leave(cx));
        }
        self.active = Some(source);
        self.selected = None;
        self.description_open = false;
        self.commits_expanded.clear();
        self.branch = None;
        self.pending_update = None;
        self.revisions.clear();
        self.branch_target = None;
        self.before_branch = None;
        self.selected_group = None;
        self.group_problem = None;
        // A ref tip belongs to the repository that was showing; another source
        // must not inherit a reveal or an inspection requested for it.
        self.inspected_ref = None;
        self.pending_ref_tip = None;
        self.history_notice = None;
        // The followed file's history described the source being left, so its
        // rows are no longer destinations in this workspace.
        self.leave_follow_scope();
        // The outline described the previous source. It is suspended until the
        // new source has data, so an old group can never navigate content the
        // workspace no longer shows.
        self.observed_groups_for = None;
        self.suspend_groups(cx);
        self.detail.update(cx, |detail, cx| detail.clear(cx));
        // The command may have been activated from the keyboard: move the
        // keyboard owner into the review, at the comparison list. A background
        // result has no window to focus through; the next pointer or Tab lands
        // there, and the selection itself is already made.
        if let Some(window) = window {
            self.history_focus.focus(window, cx);
        }
        self.sync_review_groups(cx);
        self.note_review(cx);
        cx.notify();
    }

    /// Open the searchable repository picker.
    ///
    /// The path is entered, not guessed: opening walks no parent directory and
    /// consults no environment override. Repositories visited earlier in this
    /// session are listed beside the field, so returning to one is a selection
    /// rather than retyping its path. Both the dialog's confirm button and Enter
    /// reach the same command.
    fn open_repository_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(PickerKind::Repository, window, cx);
    }

    /// Hand an entered path to the local-repository capability.
    fn open_repository(&mut self, path: String, cx: &mut Context<Self>) {
        let path = path.trim().to_owned();
        if path.is_empty() {
            return;
        }
        self.choose_repository(path.into(), cx);
    }

    /// Replace the workspace's repository context with `path`.
    fn choose_repository(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.picker = None;
        // The reviewer chose where to read: the review of an earlier run is no
        // longer being brought back. Its draft stays saved.
        self.leave_resume(cx);
        self.local.update(cx, |local, cx| local.open(path, cx));
    }

    /// Inspect a ref's own history, or return to the default history.
    ///
    /// The ref is never checked out: only the history being read changes, and a
    /// request that cannot start is reported where the comparison belongs. The
    /// chosen ref is also the explicit inspection intent the chrome states, even
    /// when it names the same commit as the checked-out branch.
    fn choose_ref(&mut self, tip: Option<proofread_git::RefTip>, cx: &mut Context<Self>) {
        self.picker = None;
        self.drop_branch_review(cx);
        self.history_notice = None;
        self.pending_ref_tip = None;
        // A ref scope narrows the commits the workspace holds, so a file scope
        // whose rows may lie outside it is left: the reviewer is returning to
        // the review they were reading, not losing it.
        self.leave_follow_scope();
        let target = tip.as_ref().map(|tip| tip.name().to_owned());
        self.inspected_ref = tip;
        match self
            .local
            .update(cx, |local, cx| local.inspect_ref(target, cx))
        {
            Ok(()) => {}
            Err(problem) => {
                self.inspected_ref = None;
                self.detail
                    .update(cx, |detail, cx| detail.show_problem(problem, cx));
            }
        }
    }

    /// Open an existing worktree of the repository already shown.
    fn choose_worktree(&mut self, path: std::path::PathBuf, name: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.leave_resume(cx);
        self.drop_branch_review(cx);
        self.inspected_ref = None;
        self.pending_ref_tip = None;
        self.history_notice = None;
        self.local
            .update(cx, |local, cx| local.switch_worktree(path, name, cx));
    }

    /// React to the local capability: an opened repository, a page, or a commit.
    fn on_local_event(&mut self, event: LocalGitEvent, cx: &mut Context<Self>) {
        // An update's own read is applied or failed as one step; it is never
        // the review's own read.
        if self.on_update_read(&event, cx) {
            return;
        }
        match event {
            LocalGitEvent::TipsChecked { base, head, result } => {
                self.on_tips_checked(&base, &head, result, cx);
            }
            LocalGitEvent::RepositoryChanged => {
                self.advance_pending_ref_tip(cx);
                self.advance_pending_follow(cx);
                // The displayed context is the repository, the checkout, and the
                // ref scope together: a page for another one of them must not
                // re-enter or clear the workspace's source.
                let identity = self.local.read(cx).context_key();
                let Some(identity) = identity else {
                    return;
                };
                // A new repository, or the same one reopened, replaces the
                // workspace's source; a page arriving for the repository already
                // on screen does not.
                if self.observed_repository.as_deref() != Some(identity.as_str()) {
                    self.observed_repository = Some(identity);
                    // A followed file belongs to the repository that answered
                    // about it; another repository's history is not its history.
                    self.leave_follow_scope();
                    self.local_description = None;
                    // A replaced repository or checkout has no ref being
                    // inspected; a ref scope keeps its explicit intent.
                    if self.local.read(cx).target().is_none() {
                        self.inspected_ref = None;
                    }
                    self.local_outcome = None;
                    // A pull request that is being resumed stays on screen
                    // while the checkout it was started beside is reopened.
                    let settled = !matches!(
                        self.local.read(cx).state(),
                        LocalRepositoryState::Opening { .. }
                    );
                    let holds_forge = self.keep_forge_through_restore
                        && matches!(self.active, Some(ActiveSource::Forge { .. }));
                    if settled {
                        self.keep_forge_through_restore = false;
                    }
                    if !holds_forge {
                        self.enter_source(ActiveSource::Local, None, cx);
                    }
                }
                self.advance_resume_for_repository(cx);
                if self.active == Some(ActiveSource::Local)
                    && self.selected.is_none()
                    && let Some(first) = self.comparison_order(cx).into_iter().next()
                {
                    self.select_comparison(first, cx);
                }
                // Only a context the workspace actually shows is remembered: a
                // refused path or a rejected worktree never reaches the store.
                // A checkout's own read-back lands here too, so the context it
                // committed is queued *before* the settlement is declared and the
                // close re-asked; the save it starts then keeps that close
                // waiting until it is on disk.
                self.note_committed_context(cx);
                cx.notify();
            }
            LocalGitEvent::Prepared {
                commit,
                base,
                review,
                presentation,
            } => {
                // Only the commit the workspace still selects may replace what
                // the detail shows: a late answer for an abandoned selection is
                // dropped, not displayed. The local capability has already
                // refused an answer for a parent that was replaced.
                if self.active != Some(ActiveSource::Local)
                    || self.selected.as_ref() != Some(&commit)
                {
                    return;
                }
                let review = *review;
                let shown = review.comparison().clone();
                self.local_outcome = Some(LocalOutcome {
                    commit: commit.clone(),
                    base,
                    shown: true,
                });
                self.local_description = Some(review.description().clone());
                self.detail.update(cx, |detail, cx| {
                    detail.show_prepared(&shown, *presentation, cx)
                });
                self.verify_follow_landing(cx);
                cx.notify();
            }
            LocalGitEvent::BranchPrepared {
                request,
                review,
                presentation,
            } => {
                // Only the branch comparison the workspace still shows may
                // replace what the detail holds: an answer for another pair of
                // revisions, or another mode, is dropped.
                let Some(branch) = self.branch.as_mut() else {
                    return;
                };
                if branch.request() != &request {
                    return;
                }
                let review = *review;
                let shown = review.comparison().clone();
                branch.ready(review);
                self.detail.update(cx, |detail, cx| {
                    detail.show_prepared(&shown, *presentation, cx)
                });
                self.finish_branch_resume(&request, cx);
                self.note_review(cx);
                cx.notify();
            }
            LocalGitEvent::BranchPreparationFailed { request, message } => {
                let Some(branch) = self.branch.as_mut() else {
                    return;
                };
                if branch.request() != &request {
                    return;
                }
                branch.failed();
                self.fail_branch_resume(&request, &message, cx);
                self.detail
                    .update(cx, |detail, cx| detail.show_problem(message, cx));
                cx.notify();
            }
            LocalGitEvent::CheckoutStatusChanged => {
                // The status line and the running command changed; what the
                // workspace displays is untouched until the checkout reports.
                // The command is terminal here only when the write is gone *and*
                // its outcome is already stated (a refusal or a failure). A write
                // that simply finished is still settling: its read-back, or the
                // occupied branch's worktree open, comes later and is what makes
                // the actual context known — so the window keeps waiting for it.
                // A status line is not a terminal state: the command may still be
                // reading its actual state back. The re-ask happens on the owned
                // terminal event below, never here, so a pending participant
                // cannot make the handler loop on its own status event.
                cx.notify();
            }
            LocalGitEvent::CheckoutSettled => {
                // The command's actual state is recorded and, when it belongs to
                // this workspace, shown. The committed context is queued before
                // the close is asked again, so a deferred close cannot complete
                // between a checkout settling and its context reaching the file;
                // the save it starts then keeps that close waiting until on disk.
                self.note_committed_context(cx);
                self.complete_deferred_close(cx);
                cx.notify();
            }
            LocalGitEvent::CheckoutFinished => {
                // The owner read this checkout's actual state back. The branch
                // label, the status and the rows are the real ones now; what the
                // reviewer was reading is theirs to keep where it still resolves,
                // and is dropped where it does not.
                let identity = self.local.read(cx).context_key();
                let still_listed = self.selected.as_ref().is_some_and(|selected| {
                    self.local
                        .read(cx)
                        .history_entries()
                        .iter()
                        .any(|entry| &entry.comparison_id() == selected)
                });
                // This context has been observed at its current identity, so the
                // re-read below is not treated as a new repository that would
                // re-enter the source (and drop the reviewer's own scope).
                self.observed_repository = identity;
                self.pending_ref_tip = None;
                if let Some(request) = self.branch.as_ref().map(|branch| branch.request().clone()) {
                    // A branch comparison is pinned to commits, so a checkout
                    // cannot change what it shows; its read was dropped with the
                    // old context and is simply asked for again.
                    self.start_branch(request, cx);
                } else if let Some(selected) = self.selected.clone() {
                    if still_listed {
                        // The selection is still a commit of the rows shown. The
                        // owner dropped the prepared comparison with the old
                        // context, so it is requested again from the actual
                        // repository — with the baseline the reviewer chose, not
                        // silently reset to the first parent.
                        let base = self
                            .local_outcome
                            .as_ref()
                            .filter(|outcome| outcome.commit == selected)
                            .map(|outcome| outcome.base.clone())
                            .or_else(|| self.pending_parent(cx).map(ComparisonBase::Parent))
                            .unwrap_or(ComparisonBase::FirstParent);
                        self.local_outcome = None;
                        self.detail
                            .update(cx, |detail, cx| detail.begin_comparison(&selected, cx));
                        let started = self.local.update(cx, |local, cx| {
                            local.request_commit(&selected, base.clone(), cx)
                        });
                        if let Err(problem) = started {
                            self.local_outcome = Some(LocalOutcome {
                                commit: selected,
                                base,
                                shown: false,
                            });
                            self.detail
                                .update(cx, |detail, cx| detail.show_problem(problem, cx));
                        }
                    } else {
                        // The rows no longer contain what was selected, so the
                        // comparison no longer describes anything on screen.
                        self.local_description = None;
                        self.local_outcome = None;
                        self.selected = None;
                        self.selected_group = None;
                        self.group_member = 0;
                        self.group_problem = None;
                        self.observed_groups_for = None;
                        self.suspend_groups(cx);
                        self.detail.update(cx, |detail, cx| detail.clear(cx));
                        if self.active == Some(ActiveSource::Local)
                            && let Some(first) = self.comparison_order(cx).into_iter().next()
                        {
                            self.select_comparison(first, cx);
                        }
                    }
                }
                self.history_notice = None;
                // The write's own read is what the workspace now shows, so the
                // context that belongs in the state file is this committed one —
                // queued before the close is considered, so a deferred close
                // never completes between a checkout finishing and its new
                // context being saved. The save that this queues keeps the close
                // waiting until it has drained.
                self.note_committed_context(cx);
                cx.notify();
            }
            LocalGitEvent::PreparationFailed {
                commit,
                base,
                description,
                message,
            } => {
                if self.active != Some(ActiveSource::Local)
                    || self.selected.as_ref() != Some(&commit)
                {
                    return;
                }
                self.follow_landing = None;
                // The attempt failed: no comparison is displayed, so the band
                // says which endpoints could not be read and marks no parent as
                // current. The commit's own metadata and parents stay, so the
                // choices it really has remain usable for recovery.
                self.local_outcome = Some(LocalOutcome {
                    commit,
                    base,
                    shown: false,
                });
                if let Some(description) = description {
                    self.local_description = Some(*description);
                }
                self.detail
                    .update(cx, |detail, cx| detail.show_problem(message, cx));
                cx.notify();
            }
        }
    }

    /// The active source's review, as the grouping provider needs it.
    ///
    /// Returns the source, its comparisons in display order, and a fingerprint
    /// of both. `None` means the source has no review to organize yet — it is
    /// still loading, or none is shown.
    fn active_review_for_groups(
        &self,
        cx: &App,
    ) -> Option<(proofread_review::ReviewSource, Vec<Comparison>, String)> {
        match &self.active {
            None => None,
            Some(ActiveSource::Sample) => {
                let sample = self.sample.as_ref()?;
                let comparisons: Vec<Comparison> = sample
                    .commits()
                    .iter()
                    .map(|commit| commit.comparison().clone())
                    .collect();
                let source = sample.source().clone();
                let fingerprint = groups_fingerprint(&source, &comparisons);
                Some((source, comparisons, fingerprint))
            }
            Some(ActiveSource::Local) => None,
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                let ready = host.forge_selected().as_deref() == Some(provider.as_str());
                let reviews: Option<ReviewSet> = ready.then(|| host.forge_reviews()).flatten();
                let reviews = reviews?;
                let comparisons: Vec<Comparison> = reviews
                    .reviews()
                    .iter()
                    .flat_map(|review| review.comparisons().iter().cloned())
                    .collect();
                let source = reviews.source().clone();
                let fingerprint = groups_fingerprint(&source, &comparisons);
                Some((source, comparisons, fingerprint))
            }
        }
    }

    /// Offer the active review to the loaded grouping provider.
    ///
    /// The provider organizes whichever source the workspace shows — the
    /// built-in sample or a forge provider's current review set — so groups
    /// always describe the data on screen. A source that is still loading is
    /// suspended rather than grouped: an answer for another review must not
    /// stay live, and an obsolete group reference is refused when it is
    /// selected.
    fn sync_review_groups(&mut self, cx: &mut Context<Self>) {
        let Some((source, comparisons, fingerprint)) = self.active_review_for_groups(cx) else {
            self.suspend_groups(cx);
            return;
        };
        if self.observed_groups_for.as_deref() == Some(fingerprint.as_str()) {
            return;
        }
        self.observed_groups_for = Some(fingerprint);
        self.extensions.update(cx, |host, cx| {
            host.observe_review(&source, comparisons.iter(), cx)
        });
    }

    /// Suspend the outline until a source supplies a review.
    ///
    /// The empty fingerprint means "already suspended": a host notification
    /// cannot make the workspace suspend the same review twice.
    fn suspend_groups(&mut self, cx: &mut Context<Self>) {
        if self.observed_groups_for.as_deref() == Some("") {
            return;
        }
        self.observed_groups_for = Some(String::new());
        self.extensions
            .update(cx, |host, cx| host.suspend_review(cx));
    }

    /// One comparison of the active source, by its stable identity.
    fn comparison_for(&self, id: &ComparisonId, cx: &App) -> Option<Comparison> {
        match &self.active {
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()?
                .commit(id)
                .map(|commit| commit.comparison().clone()),
            Some(ActiveSource::Local) => None,
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return None;
                }
                host.forge_reviews()?.comparison(id).cloned()
            }
            None => None,
        }
    }

    /// Select one comparison and show it in the detail region.
    ///
    /// The identity is the workspace's selection parameter regardless of which
    /// source supplied the comparison. The detail decides whether the content
    /// it already shows is the same comparison.
    fn select_comparison(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        // Choosing a commit in the default history is not inspecting a
        // reference: whatever ref was being inspected no longer describes what
        // is shown, and a reveal queued for it must not override this newer
        // choice. Inside an inspected ref's own scope the explicit intent is
        // still true, so it survives an ordinary ancestor-commit selection.
        if self.local.read(cx).target().is_none() {
            self.inspected_ref = None;
        }
        self.pending_ref_tip = None;
        self.history_notice = None;
        if self.active == Some(ActiveSource::Local) {
            // A commit chosen in the history is a different subject from a
            // branch comparison: the branch review is left, not stacked.
            self.drop_branch_review(cx);
            // Choosing the comparison already on screen is not a navigation
            // step: it must not restart the read, drop the reviewer's file and
            // change, or discard plugin work that still describes what is
            // shown. A different baseline of the same commit is a different
            // comparison with its own identity, so only the exact comparison is
            // short-circuited — and a pending or failed preparation is never
            // "showing", so its explicit retry still runs.
            if self.selected.as_ref() == Some(&id) && self.detail.read(cx).shows_comparison(&id) {
                return;
            }
            // A repository comparison is read and diffed on the background
            // executor. The detail states that it is loading and invalidates
            // the previous comparison's plugin work before the fallible read
            // starts; the prepared result arrives through the local capability.
            self.show_local_at(id, ComparisonBase::FirstParent, cx);
            return;
        }
        let Some(comparison) = self.comparison_for(&id, cx) else {
            return;
        };
        self.selected = Some(id);
        // The comparison changed: a group that described the previous one is no
        // longer the outline's selection. Group navigation re-establishes its
        // own selection after this call.
        self.selected_group = None;
        self.group_member = 0;
        self.detail
            .update(cx, |detail, cx| detail.show(&comparison, cx));
        cx.notify();
    }

    /// Begin choosing a branch comparison: the target first, then the feature.
    ///
    /// Both choices are reads. Nothing is checked out, so the reviewer's
    /// checkout, refs, index, and working files stay exactly as they were.
    fn begin_branch_choice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.local.read(cx).summary().is_none() {
            // Comparing needs a repository: say so and lead to opening one,
            // rather than leaving the key and the button silent.
            self.open_picker_because(
                PickerKind::Repository,
                Some(COMPARE_NEEDS_REPOSITORY),
                window,
                cx,
            );
            return;
        }
        self.branch_target = None;
        self.open_picker(PickerKind::BranchTarget, window, cx);
    }

    /// Remember the target and ask for the feature.
    fn choose_branch_target(&mut self, tip: RefTip, window: &mut Window, cx: &mut Context<Self>) {
        self.branch_target = Some(tip);
        self.open_picker(PickerKind::BranchFeature, window, cx);
    }

    /// Pin both chosen refs and show what the feature proposes since the merge
    /// base, which is where every branch review starts.
    fn choose_branch_feature(&mut self, feature: RefTip, cx: &mut Context<Self>) {
        self.picker = None;
        let Some(target) = self.branch_target.take() else {
            return;
        };
        let pin = |tip: &RefTip| PinnedRevision::new(tip.display(), tip.oid());
        let request =
            BranchRequest::new(pin(&target), pin(&feature), BranchComparisonMode::MergeBase);
        self.leave_resume(cx);
        self.show_branch(request, cx);
    }

    /// Show one branch comparison.
    ///
    /// The request is already pinned, so it is the whole identity of what is
    /// shown: asking again for the comparison on screen, or on its way, changes
    /// nothing, and a failed one is read again.
    fn show_branch(&mut self, request: BranchRequest, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        if self
            .branch
            .as_ref()
            .is_some_and(|branch| branch.request() == &request && branch.is_current())
        {
            return;
        }
        if self.branch.is_none() {
            self.before_branch = self.selected.clone();
        }
        self.leave_follow_scope();
        self.pending_ref_tip = None;
        self.history_notice = None;
        self.local_description = None;
        self.local_outcome = None;
        self.local.update(cx, |local, _| local.cancel_commit());
        self.start_branch(request, cx);
    }

    /// Read the branch comparison again, whatever was on screen.
    fn start_branch(&mut self, request: BranchRequest, cx: &mut Context<Self>) {
        // A read of the review itself supersedes an update still being read.
        self.cancel_update();
        let id = request.comparison_id();
        self.selected = Some(id.clone());
        self.selected_group = None;
        self.group_member = 0;
        let mut review = BranchReview::preparing(request.clone());
        if let Some(earlier) = self.branch.as_ref() {
            // The same review read again — in the other mode, or after a
            // checkout — keeps what the reviewer chose to have open.
            review.keep_disclosure_of(earlier);
        }
        self.branch = Some(review);
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&id, cx));
        let started = self
            .local
            .update(cx, |local, cx| local.request_branch(request, cx));
        if let Err(problem) = started {
            // The detail was just told this comparison is being prepared, so a
            // request that could not start is answered here.
            if let Some(branch) = self.branch.as_mut() {
                branch.failed();
            }
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
        self.note_review(cx);
        cx.notify();
    }

    /// Compare the same two pinned revisions in another mode.
    pub(crate) fn set_branch_mode(&mut self, mode: BranchComparisonMode, cx: &mut Context<Self>) {
        let Some(branch) = self.branch.as_ref() else {
            return;
        };
        let request = branch.request().in_mode(mode);
        self.show_branch(request, cx);
    }

    /// Switch between the merge-base and the tip-to-tip comparison.
    fn toggle_branch_mode(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.branch.as_ref() else {
            return;
        };
        let mode = match branch.request().mode() {
            BranchComparisonMode::MergeBase => BranchComparisonMode::TipToTip,
            BranchComparisonMode::TipToTip => BranchComparisonMode::MergeBase,
        };
        self.set_branch_mode(mode, cx);
    }

    /// Show or hide what stands behind the review on screen: a branch's own
    /// commits, or a pull request's description and then its commits.
    pub(crate) fn toggle_review_context(&mut self, cx: &mut Context<Self>) {
        if let Some(branch) = self.branch.as_mut() {
            branch.toggle_commits();
        } else {
            self.description_open = !self.description_open;
            if self.description_open && matches!(self.active, Some(ActiveSource::Forge { .. })) {
                // The commits are read the first time they are wanted, and a
                // provider that does not list them is never asked.
                self.extensions
                    .update(cx, |host, cx| host.show_forge_commits(cx));
            }
        }
        cx.notify();
    }

    /// Open one commit of the feature on its own, which leaves the aggregate
    /// review: the commit is a different subject, read from its own parent.
    pub(crate) fn open_branch_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        self.select_comparison(commit_comparison_id(oid), cx);
    }

    /// Leave the branch review for the commit the reviewer came from.
    pub(crate) fn close_branch_review(&mut self, cx: &mut Context<Self>) {
        if !self.drop_branch_review(cx) {
            return;
        }
        let order = self.comparison_order(cx);
        let target = self
            .before_branch
            .take()
            .filter(|id| order.contains(id))
            .or_else(|| order.into_iter().next());
        if let Some(id) = target {
            self.select_comparison(id, cx);
        }
        cx.notify();
    }

    /// Stop showing a branch review and clear what it put on screen.
    ///
    /// Returns whether there was one. The caller decides what is shown next:
    /// the history navigations that call this select a comparison of their own.
    fn drop_branch_review(&mut self, cx: &mut Context<Self>) -> bool {
        if self.branch.take().is_none() {
            return false;
        }
        self.pending_update = None;
        self.revisions.clear();
        self.detail.update(cx, |detail, cx| {
            detail.set_updated_paths(Default::default(), cx)
        });
        self.local.update(cx, |local, _| local.cancel_branch());
        self.selected = None;
        self.selected_group = None;
        self.group_member = 0;
        self.detail.update(cx, |detail, cx| detail.clear(cx));
        self.note_review(cx);
        true
    }

    /// Show one commit of the open repository at an explicit baseline.
    ///
    /// This is the one place a local comparison read is started: an ordinary
    /// commit selection, a followed row, and the return to a review all arrive
    /// here with the baseline they mean, so the selection, the band, and the
    /// detail region describe the same request. The detail region owns where
    /// inside the comparison the reviewer lands; a caller that named a
    /// destination has already given it that intent.
    fn show_local_at(
        &mut self,
        commit: ComparisonId,
        base: ComparisonBase,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(commit.clone());
        self.selected_group = None;
        self.group_member = 0;
        self.local_description = None;
        self.local_outcome = None;
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&commit, cx));
        let started = self.local.update(cx, |local, cx| {
            local.request_commit(&commit, base.clone(), cx)
        });
        if let Err(problem) = started {
            // The detail was just told this comparison is being prepared, so a
            // request that could not start must be answered here rather than
            // leaving the region waiting for a result that will never arrive.
            self.local_outcome = Some(LocalOutcome {
                commit,
                base,
                shown: false,
            });
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
        cx.notify();
    }

    /// Put the file the detail region is showing in scope: its history across
    /// the repository's commits.
    ///
    /// The command acts on a file that exists on screen, so the file is taken
    /// from the region rather than inferred from the comparison. The comparison
    /// being left — its commit, its baseline, and the file and change the
    /// reviewer is reading — is captured first: returning must restore all
    /// three, not just reopen the commit.
    fn follow_selected_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A scope that is already open is left by its own command, not replaced:
        // re-following from inside the scope would move the review position the
        // return is for, which is the one thing the scope promises not to lose.
        if self.active != Some(ActiveSource::Local)
            || self.follow.is_some()
            || self.branch.is_some()
        {
            return;
        }
        let Some(repository) = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf())
        else {
            return;
        };
        let Some(commit) = self.selected.clone() else {
            return;
        };
        let (Some(path), Some(position)) = (
            self.detail.read(cx).selected_file_path(),
            self.detail.read(cx).position(),
        ) else {
            return;
        };
        // The path is what the comparison printed, and it is also this
        // repository's own name for the file: a path the adapter did not
        // produce is refused instead of being followed as some other file.
        let Some(file) = FileHistoryPath::from_display(&path) else {
            self.history_notice = Some(format!(
                "`{path}` cannot be followed: it is not a path this repository reported."
            ));
            cx.notify();
            return;
        };
        let base = self
            .local_outcome
            .as_ref()
            .filter(|outcome| outcome.commit == commit && outcome.shown)
            .map(|outcome| outcome.base.clone())
            .unwrap_or(ComparisonBase::FirstParent);
        let origin = FollowOrigin {
            commit,
            base,
            position,
        };
        self.history_notice = None;
        self.follow = Some(FollowScope::reading(file.clone(), origin));
        self.follow_scroll = VirtualListScrollHandle::new();
        self.pending_follow = None;
        self.spawn_follow_read(file, repository, cx);
        // The scope is a list in the history pane, so that is where the next
        // choice is made: the keyboard owner moves there, exactly as it does
        // when a source is opened.
        self.history_focus.focus(window, cx);
    }

    /// Read the followed file's history again, keeping the scope and its origin.
    ///
    /// A read that failed is the one state the reviewer can act on without
    /// leaving the scope, so the retry is a control in the scope itself rather
    /// than a second key to remember.
    pub(crate) fn retry_follow(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.follow.as_ref().map(|scope| scope.path().clone()) else {
            return;
        };
        let Some(repository) = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf())
        else {
            return;
        };
        if let Some(scope) = self.follow.as_mut() {
            scope.restart();
        }
        self.spawn_follow_read(file, repository, cx);
    }

    /// Ask the adapter for one file's history, off the UI thread.
    ///
    /// The answer belongs to the request that asked for it: every request takes
    /// a new generation, and an answer is only applied while that generation is
    /// current and the same repository is still open. Leaving the scope, opening
    /// another file, or opening another repository therefore drops a late
    /// answer instead of showing a scope nobody asked for.
    fn spawn_follow_read(
        &mut self,
        file: FileHistoryPath,
        repository: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.follow_request = self.follow_request.wrapping_add(1);
        let request = self.follow_request;
        let requested = repository.clone();
        self.follow_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    proofread_git::read_file_history(&repository, &file, FILE_HISTORY_LIMIT)
                        .map_err(|problem| problem.message().to_owned())
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_follow(request, &requested, page, cx)
            })
            .ok();
        }));
        cx.notify();
    }

    /// Apply the answer to the scope that asked for it, or drop it.
    fn finish_follow(
        &mut self,
        request: u64,
        repository: &std::path::Path,
        page: Result<FileHistoryPage, String>,
        cx: &mut Context<Self>,
    ) {
        if request != self.follow_request {
            return;
        }
        // The answer describes the object store of one repository; a scope still
        // on screen belongs to it only while it is the open one.
        let open = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf());
        if open.as_deref() != Some(repository) {
            return;
        }
        let Some(scope) = self.follow.as_mut() else {
            return;
        };
        match page {
            Ok(page) => scope.finish(page),
            Err(problem) => scope.fail(problem),
        }
        cx.notify();
    }

    /// Show one commit of the followed file's history.
    ///
    /// The row is a destination, not a filter: the commit's own comparison is
    /// selected and the followed file is where the reviewer lands inside it, so
    /// reading this file's change at that commit never means finding the file
    /// again. A row whose commit is not part of the read history yet is read on
    /// until it is, so the row never selects a different commit than it names.
    pub(crate) fn select_follow_row(&mut self, commit: ComparisonId, cx: &mut Context<Self>) {
        let Some(scope) = self.follow.as_ref() else {
            return;
        };
        let Some(entry) = scope.entry(&commit) else {
            return;
        };
        self.pending_follow = Some(FollowTarget {
            commit,
            path: entry.path().display().to_owned(),
        });
        self.advance_pending_follow(cx);
    }

    /// Show the commit picked in the scope, reading pages until it is held.
    ///
    /// A followed row can name a commit older than the pages read so far. The
    /// selection is held back until the commit exists in the history, so the row
    /// never selects a different commit than the one it names.
    fn advance_pending_follow(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.pending_follow.clone() else {
            return;
        };
        let loaded = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .any(|entry| entry.comparison_id() == target.commit);
        if loaded {
            self.pending_follow = None;
            self.history_notice = None;
            self.follow_landing = Some(target.clone());
            // The landing is claimed before the comparison starts: the detail
            // gives an unclaimed intent to the next comparison that starts, so
            // this row's file is where that read lands, and an intent whose
            // selection was replaced is discarded instead of following the
            // newer comparison. A followed row is a commit of this repository,
            // and its history row reviews it against its own baseline.
            self.detail.update(cx, |detail, _| {
                detail.land_next_on(DetailPosition::at_path(target.path))
            });
            self.show_local_at(target.commit, ComparisonBase::FirstParent, cx);
            self.reveal_selected_row(cx);
            return;
        }
        if self.local.read(cx).has_more() && self.local.read(cx).target().is_none() {
            self.local.update(cx, |local, cx| local.load_more(cx));
            return;
        }
        self.pending_follow = None;
        self.follow_landing = None;
        if let Some(scope) = self.follow.as_mut() {
            let commit = target.commit.as_str().to_owned();
            scope.note(Some(format!(
                "{commit} is not part of the history read from this repository, so its comparison cannot be shown."
            )));
        }
        cx.notify();
    }

    /// Leave the file's history and restore the review the reviewer left.
    ///
    /// The comparison, its baseline, and the file and change that was being read
    /// all return: coming back to the original review position is what makes the
    /// scope a detour rather than a replacement. The captured position is handed
    /// to the detail as the one-shot landing for the comparison it re-reads,
    /// because the remembered position for that comparison may have been updated
    /// while the reviewer was inside the scope.
    pub(crate) fn return_to_review(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.follow.take() else {
            return;
        };
        // A read still running belongs to the scope that was left.
        self.follow_request = self.follow_request.wrapping_add(1);
        self.pending_follow = None;
        self.follow_landing = None;
        let origin = scope.origin();
        let commit = origin.commit.clone();
        let base = origin.base.clone();
        let landing = origin.position.clone();
        // The captured position is the landing this return is for: it is claimed
        // by the comparison started below, so the reviewer comes back to the
        // very file and change they left rather than to the comparison's first
        // one or to a remembered position that moved while the scope was open.
        self.detail
            .update(cx, |detail, _| detail.land_next_on(landing));
        self.show_local_at(commit, base, cx);
        self.reveal_selected_row(cx);
    }

    /// Drop the file scope because the repository it described is gone.
    ///
    /// A scope names one repository's objects; entering another repository,
    /// checkout, or review makes every row of it a claim about something the
    /// workspace no longer shows.
    fn leave_follow_scope(&mut self) {
        if self.follow.take().is_some() {
            self.follow_request = self.follow_request.wrapping_add(1);
            self.pending_follow = None;
            self.follow_landing = None;
        }
    }

    /// The file scope the history pane is showing, if one is open.
    pub(crate) fn followed(&self) -> Option<&FollowScope> {
        self.follow.as_ref()
    }

    /// The comparison the workspace has selected, by its stable identity.
    pub(crate) fn selection(&self) -> Option<&ComparisonId> {
        self.selected.as_ref()
    }

    /// The scope's own order, when the history pane shows a file's history.
    fn follow_order(&self) -> Option<Vec<ComparisonId>> {
        let scope = self.follow.as_ref()?;
        Some(
            scope
                .entries()
                .iter()
                .map(FileHistoryEntry::comparison_id)
                .collect(),
        )
    }

    /// The comparisons the history pane's keyboard navigation steps through.
    ///
    /// It is the list the pane currently shows: the followed file's commits
    /// while a scope is open, the repository's own commits otherwise.
    fn navigation_order(&self, cx: &App) -> Vec<ComparisonId> {
        self.follow_order()
            .unwrap_or_else(|| self.comparison_order(cx))
    }

    /// Select one row of the list the history pane is showing.
    fn select_listed(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        if self
            .follow
            .as_ref()
            .is_some_and(|scope| scope.entry(&id).is_some())
        {
            self.select_follow_row(id, cx);
            return;
        }
        self.select_comparison(id, cx);
    }

    /// Say so when the row the scope asked for did not land on its file.
    ///
    /// The detail refuses to land on a file a comparison does not have, rather
    /// than selecting a same-numbered different one, so the scope states the
    /// mismatch instead of leaving the reviewer reading another file. Only the
    /// presentation the scope itself asked for is checked: moving files inside
    /// a comparison, or an answer arriving for something else, is not a landing.
    fn verify_follow_landing(&mut self, cx: &App) {
        let Some(commit) = self.selected.clone() else {
            return;
        };
        let Some(target) = self
            .follow_landing
            .as_ref()
            .filter(|target| target.commit == commit)
            .cloned()
        else {
            return;
        };
        self.follow_landing = None;
        let arrived =
            self.detail.read(cx).selected_file_path().as_deref() == Some(target.path.as_str());
        if let Some(scope) = self.follow.as_mut() {
            scope
                .note((!arrived).then(|| {
                    format!("This commit's comparison does not contain {}.", target.path)
                }));
        }
    }

    /// Compare the selected commit with one of the parents it really has.
    ///
    /// A parent is an explicit baseline: the comparison identity, both snapshot
    /// identities, and the prepared content all follow from it. The comparison
    /// on screen and the plugin work that belonged to it are invalidated before
    /// the fallible read starts, and the local capability drops a late answer
    /// for a parent the user has already replaced.
    fn select_parent(&mut self, parent: &ComparisonParent, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.branch.is_some() {
            return;
        }
        let Some(commit) = self.selected.clone() else {
            return;
        };
        // Asking again for the comparison already shown, or already being
        // prepared, changes nothing. Whether one is shown is decided by the
        // comparison the detail region actually holds — a retained review's
        // metadata is not evidence that its comparison is on screen.
        let pending = self.pending_parent(cx);
        if pending.as_ref() == Some(parent) {
            return;
        }
        if pending.is_none() && self.is_showing_parent(&commit, parent, cx) {
            return;
        }
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&commit, cx));
        let base = ComparisonBase::Parent(parent.clone());
        let started = self.local.update(cx, |local, cx| {
            local.request_commit(&commit, base.clone(), cx)
        });
        if let Err(problem) = started {
            // A request that could not start is an outcome of its own: nothing
            // is displayed, and the band must not fall back to the comparison
            // this choice replaced.
            self.local_outcome = Some(LocalOutcome {
                commit,
                base,
                shown: false,
            });
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
        cx.notify();
    }

    /// Move to the previous or next parent of the selected commit.
    ///
    /// A commit with one parent, and a root commit, have no alternative
    /// baseline: the command does nothing instead of presenting a choice that
    /// does not exist.
    fn step_parent(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.branch.is_some() {
            return;
        }
        let Some(description) = self.local_description.as_ref() else {
            return;
        };
        let parents = description.parents().to_vec();
        let baseline = self
            .attempted_baseline()
            .flatten()
            .or_else(|| description.first_parent().cloned());
        if parents.len() < 2 {
            return;
        }
        let current = self
            .pending_parent(cx)
            .or(baseline)
            .and_then(|parent| {
                parents
                    .iter()
                    .position(|candidate| candidate.oid() == parent.oid())
            })
            .unwrap_or(0);
        let target = (current as isize + delta).clamp(0, parents.len() as isize - 1) as usize;
        if target == current {
            return;
        }
        let parent = parents[target].clone();
        self.select_parent(&parent, cx);
    }

    /// The parent whose comparison is being prepared, when one is.
    ///
    /// The band names this comparison while it loads, so the visible target and
    /// the selected parent choice describe the request rather than the previous
    /// answer.
    fn pending_parent(&self, cx: &App) -> Option<ComparisonParent> {
        let local = self.local.read(cx);
        let preparing = local.preparing()?;
        if self.selected.as_ref() != Some(preparing.commit()) {
            return None;
        }
        match preparing.base() {
            ComparisonBase::Parent(parent) => Some(parent.clone()),
            ComparisonBase::FirstParent => None,
        }
    }

    /// The parent an attempt's baseline names, in the selected commit's terms.
    ///
    /// `None` is the empty tree a root commit is compared with.
    fn resolve_baseline(&self, base: &ComparisonBase) -> Option<ComparisonParent> {
        match base {
            ComparisonBase::Parent(parent) => Some(parent.clone()),
            ComparisonBase::FirstParent => self.local_description.as_ref()?.first_parent().cloned(),
        }
    }

    /// The baseline the last completed attempt used for the selected commit.
    fn attempted_baseline(&self) -> Option<Option<ComparisonParent>> {
        let outcome = self.local_outcome.as_ref()?;
        if self.selected.as_ref() != Some(&outcome.commit) {
            return None;
        }
        Some(self.resolve_baseline(&outcome.base))
    }

    /// What the band should say about the selected commit's comparison.
    fn band_state(&self, cx: &App) -> LocalBandState {
        if let Some(parent) = self.pending_parent(cx) {
            return LocalBandState::Preparing(parent);
        }
        match (self.attempted_baseline(), self.local_outcome.as_ref()) {
            (Some(baseline), Some(outcome)) if outcome.shown => LocalBandState::Ready(baseline),
            (Some(baseline), Some(_)) => LocalBandState::Unavailable(baseline),
            _ => LocalBandState::Ready(
                self.local_description
                    .as_ref()
                    .and_then(|description| description.first_parent().cloned()),
            ),
        }
    }

    /// Whether the comparison the detail region holds is exactly this parent's.
    ///
    /// A commit's own baseline is its first parent, and the adapter canonicalises
    /// both to one comparison, so choosing the first parent explicitly while the
    /// commit's own comparison is shown must be the same request: no reload, no
    /// lost file selection, no discarded plugin work.
    fn is_showing_parent(
        &self,
        commit: &ComparisonId,
        parent: &ComparisonParent,
        cx: &App,
    ) -> bool {
        let Some(outcome) = self.local_outcome.as_ref() else {
            return false;
        };
        if !outcome.shown || &outcome.commit != commit || !self.detail.read(cx).has_comparison() {
            return false;
        }
        match &outcome.base {
            ComparisonBase::Parent(chosen) => chosen.oid() == parent.oid(),
            ComparisonBase::FirstParent => parent.is_first(),
        }
    }

    /// The group the outline currently selects, from the current host state.
    fn selected_group_view(&self, cx: &App) -> Option<ReviewGroup> {
        let selected = self.selected_group.as_ref()?;
        match self.extensions.read(cx).grouping_state() {
            GroupingState::Ready { groups, .. } => groups.group(selected).cloned(),
            _ => None,
        }
    }

    /// Resolve one of a group's ordered destinations against the active source.
    ///
    /// The destination is looked up by its position within this group only
    /// after its comparison, snapshot pair, and file have been checked against
    /// the source the workspace is showing. A destination that no longer
    /// resolves is refused with a named reason instead of being rebound to
    /// other content.
    fn resolve_group_member(
        &self,
        group: &ReviewGroup,
        index: usize,
        cx: &App,
    ) -> Result<ResolvedGroupMember, String> {
        let Some(member) = group.member(index) else {
            return Err(format!(
                "The group “{}” has no destination {}.",
                group.title(),
                index + 1
            ));
        };
        let comparison_id = member.comparison().clone();
        let Some(comparison) = self.comparison_for(&comparison_id, cx) else {
            return Err(format!(
                "The group “{}” refers to a comparison that is not part of this review.",
                group.title()
            ));
        };
        if !member.reference().matches(&comparison) {
            return Err(format!(
                "The group “{}” was organized around different versions of this comparison; \
                 it was not applied.",
                group.title()
            ));
        }
        if let Some(file) = member.file()
            && comparison.file(file).is_none()
        {
            return Err(format!(
                "The group “{}” refers to a file this comparison no longer contains.",
                group.title()
            ));
        }
        let label = match member.file() {
            Some(file) => {
                let path = comparison
                    .file(file)
                    .map_or_else(|| file.as_str().to_owned(), |held| held.path().to_owned());
                format!("{path} · {}", comparison.modified().label())
            }
            None => format!(
                "{} → {}",
                comparison.original().label(),
                comparison.modified().label()
            ),
        };
        Ok(ResolvedGroupMember {
            comparison: comparison_id,
            file: member.file().cloned(),
            label,
        })
    }

    /// Show one of the selected group's destinations, keeping the group.
    fn show_group_member(
        &mut self,
        group: &ReviewGroup,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let resolved = match self.resolve_group_member(group, index, cx) {
            Ok(resolved) => resolved,
            Err(problem) => {
                // A destination that no longer resolves leaves the shown
                // content and the group's position exactly where they are.
                self.group_problem = Some(problem);
                cx.notify();
                return false;
            }
        };
        self.group_problem = None;
        self.select_comparison(resolved.comparison, cx);
        // The group stays selected while its destination changes: the outline
        // names the meaning being reviewed, and the strip names the exact
        // comparison and file.
        self.selected_group = Some(group.id().clone());
        self.group_member = index;
        self.groups_focus.focus(window, cx);
        if let Some(file) = resolved.file {
            self.detail
                .update(cx, |detail, cx| detail.select_file(&file, cx));
        }
        cx.notify();
        true
    }

    /// Select one review group and show the first destination it names.
    ///
    /// The group's own stable identity is stored for the outline; every
    /// destination is resolved by comparison, snapshot, and file identity
    /// against the active source. A destination that no longer resolves leaves
    /// the current selection untouched and states a recoverable outcome, so a
    /// selected group can never silently land on other content.
    fn select_group(&mut self, id: &GroupId, window: &mut Window, cx: &mut Context<Self>) {
        let group = match self.extensions.read(cx).grouping_state() {
            GroupingState::Ready { groups, .. } => groups.group(id).cloned(),
            _ => None,
        };
        let Some(group) = group else {
            self.group_problem =
                Some("This group is no longer part of the loaded plugin's outline.".to_owned());
            cx.notify();
            return;
        };
        if group.member_count() == 0 {
            self.group_problem = Some(format!(
                "The group “{}” does not refer to any comparison.",
                group.title()
            ));
            cx.notify();
            return;
        }
        self.show_group_member(&group, 0, window, cx);
    }

    /// Move within the selected group's destinations by `delta`, keeping the
    /// group selected.
    fn step_group_member(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.selected_group_view(cx) else {
            return;
        };
        let count = group.member_count();
        if count == 0 {
            return;
        }
        let target = (self.group_member as isize + delta).clamp(0, count as isize - 1) as usize;
        if target == self.group_member {
            return;
        }
        self.show_group_member(&group, target, window, cx);
    }

    /// The destination strip's content for the selected group.
    fn group_member_spec(&self, cx: &App) -> Option<GroupMemberSpec> {
        let group = self.selected_group_view(cx)?;
        let count = group.member_count();
        if count == 0 {
            return None;
        }
        let position = self.group_member.min(count - 1);
        let label = self.resolve_group_member(&group, position, cx).map_or_else(
            |_| "This destination no longer resolves.".to_owned(),
            |held| held.label,
        );
        Some(GroupMemberSpec {
            position: position + 1,
            count,
            label,
        })
    }

    /// Move the outline selection by `delta` groups and show the group.
    fn step_group(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ids = match self.extensions.read(cx).grouping_state() {
            GroupingState::Ready { groups, .. } => groups
                .groups()
                .iter()
                .map(|group| group.id().clone())
                .collect::<Vec<_>>(),
            _ => return,
        };
        if ids.is_empty() {
            return;
        }
        let current = self
            .selected_group
            .as_ref()
            .and_then(|selected| ids.iter().position(|id| id == selected));
        let target = match (current, delta) {
            (Some(index), delta) => {
                (index as isize + delta).clamp(0, ids.len() as isize - 1) as usize
            }
            (None, delta) if delta < 0 => ids.len() - 1,
            (None, _) => 0,
        };
        let id = ids[target].clone();
        self.select_group(&id, window, cx);
    }

    /// Show the first or last group of the outline.
    fn select_edge_group(&mut self, last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = match self.extensions.read(cx).grouping_state() {
            GroupingState::Ready { groups, .. } => {
                let groups = groups.groups();
                if last {
                    groups.last().map(|group| group.id().clone())
                } else {
                    groups.first().map(|group| group.id().clone())
                }
            }
            _ => None,
        };
        if let Some(id) = id {
            self.select_group(&id, window, cx);
        }
    }

    /// The history list's sections for the active source.
    fn sections(&self, cx: &App) -> Vec<ReviewSection> {
        match &self.active {
            None => Vec::new(),
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()
                .map(review_source::sample_sections)
                .unwrap_or_default(),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return Vec::new();
                }
                host.forge_reviews()
                    .map(|reviews| review_source::forge_sections(&reviews))
                    .unwrap_or_default()
            }
            // The local source's order is derived from the commits themselves:
            // the graph rows format their own labels for the visible range only.
            Some(ActiveSource::Local) => Vec::new(),
        }
    }

    /// The selectable comparisons of the active source, in display order.
    fn comparison_order(&self, cx: &App) -> Vec<ComparisonId> {
        match &self.active {
            Some(ActiveSource::Local) => {
                review_source::local_order(self.local.read(cx).history_entries())
            }
            _ => review_source::comparison_ids(&self.sections(cx)),
        }
    }

    fn select_previous_commit(&mut self, cx: &mut Context<Self>) {
        let order = self.navigation_order(cx);
        let target = match self
            .selected
            .as_ref()
            .and_then(|id| order.iter().position(|candidate| candidate == id))
        {
            Some(index) => index.checked_sub(1).and_then(|at| order.get(at).cloned()),
            None => order.first().cloned(),
        };
        if let Some(id) = target {
            self.select_listed(id, cx);
            self.reveal_selected_row(cx);
        }
    }

    fn select_next_commit(&mut self, cx: &mut Context<Self>) {
        let order = self.navigation_order(cx);
        let target = match self
            .selected
            .as_ref()
            .and_then(|id| order.iter().position(|candidate| candidate == id))
        {
            Some(index) => order.get(index + 1).cloned(),
            None => order.first().cloned(),
        };
        if let Some(id) = target {
            self.select_listed(id, cx);
            self.reveal_selected_row(cx);
        }
    }

    fn select_first_commit(&mut self, cx: &mut Context<Self>) {
        let first = self.navigation_order(cx).into_iter().next();
        if let Some(id) = first {
            self.select_listed(id, cx);
            self.reveal_selected_row(cx);
        }
    }

    fn select_last_commit(&mut self, cx: &mut Context<Self>) {
        let last = self.navigation_order(cx).pop();
        if let Some(id) = last {
            self.select_listed(id, cx);
            self.reveal_selected_row(cx);
        }
    }

    /// Scroll the history list so the selected commit's row is in view.
    ///
    /// The list is virtualized, so a row far from the viewport does not exist
    /// until the list is told to scroll to it. Keyboard selection therefore
    /// reveals its row instead of changing state the reviewer cannot see.
    fn reveal_selected_row(&self, cx: &App) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        let Some(selected) = self.selected.as_ref() else {
            return;
        };
        // The pane shows one list at a time, and the selected row is revealed in
        // that one: the followed file's commits while a scope is open, the
        // repository's commits otherwise.
        if let Some(scope) = self.follow.as_ref() {
            let index = scope
                .entries()
                .iter()
                .position(|entry| &entry.comparison_id() == selected);
            if let Some(index) = index {
                self.follow_scroll
                    .scroll_to_item(index, ScrollStrategy::Center);
            }
            return;
        }
        let index = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .position(|entry| &entry.comparison_id() == selected);
        if let Some(index) = index {
            self.history_scroll
                .scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// Move the selection to the next or previous reference's tip.
    ///
    /// The tips are the repository's own refs — the checked-out branch, the
    /// other local branches, and the cached remote-tracking refs — in one
    /// stable order, so stepping through them visits each available tip once.
    /// A tip whose row has not been read yet is read before it is selected:
    /// navigating to a cached ref must not land on a different commit.
    fn select_ref_tip(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        // Aliases — a local branch and a cached remote ref naming the same
        // commit — are one destination when stepping, so a step never lands on
        // the commit it is already on. Their labels stay on the row, and a
        // picker can offer each separate identity later.
        // Inside an inspected ref's scope only tips that are reachable from it
        // are offered: stepping must not hunt for a tip whose commit the scoped
        // walk can never contain, and must not end in a spurious missing-tip
        // notice for a ref that exists in the repository.
        let scoped = self.local.read(cx).target().is_some();
        let loaded: Vec<String> = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .map(|entry| entry.oid().to_owned())
            .collect();
        let mut tips: Vec<RefTip> = Vec::new();
        for tip in self.local.read(cx).ref_tips() {
            if scoped && !loaded.iter().any(|oid| oid == tip.oid()) {
                continue;
            }
            if !tips.iter().any(|kept| kept.oid() == tip.oid()) {
                tips.push(tip.clone());
            }
        }
        if tips.is_empty() {
            return;
        }
        let current = self.selected.as_ref().and_then(|selected| {
            tips.iter()
                .position(|tip| &commit_comparison_id(tip.oid()) == selected)
        });
        let index = match (current, forward) {
            (Some(index), true) => (index + 1) % tips.len(),
            (Some(index), false) => (index + tips.len() - 1) % tips.len(),
            (None, true) => 0,
            (None, false) => tips.len() - 1,
        };
        self.inspect_ref_tip(tips[index].clone(), cx);
    }

    /// Select one reference's tip, reading further pages if its row is not read.
    fn inspect_ref_tip(&mut self, tip: RefTip, cx: &mut Context<Self>) {
        let loaded = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .any(|entry| entry.oid() == tip.oid());
        if loaded {
            self.pending_ref_tip = None;
            self.history_notice = None;
            let inspected = (!self.is_checked_out(&tip, cx)).then(|| tip.clone());
            self.select_comparison(commit_comparison_id(tip.oid()), cx);
            // The selection above is an ordinary one and clears the intent, so
            // the requested ref is recorded after it.
            self.inspected_ref = inspected;
            self.reveal_selected_row(cx);
            cx.notify();
            return;
        }
        if self.local.read(cx).has_more() && self.local.read(cx).target().is_none() {
            self.pending_ref_tip = Some(tip);
            self.local.update(cx, |local, cx| local.load_more(cx));
            return;
        }
        self.pending_ref_tip = None;
        self.history_notice = Some(format!(
            "{} is not part of the history read from this repository.",
            tip.name()
        ));
        cx.notify();
    }

    /// Read on until the ref tip the user asked for is part of the history.
    ///
    /// A cached remote-tracking ref can name a commit that is far behind the
    /// checked-out branch. The pages are read one at a time and the reveal is
    /// only decided once the tip is present, so the selection never lands on a
    /// commit the user did not ask for.
    fn advance_pending_ref_tip(&mut self, cx: &mut Context<Self>) {
        let Some(tip) = self.pending_ref_tip.clone() else {
            return;
        };
        let inspected = (!self.is_checked_out(&tip, cx)).then(|| tip.clone());
        if self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .any(|entry| entry.oid() == tip.oid())
        {
            self.pending_ref_tip = None;
            self.history_notice = None;
            self.select_comparison(commit_comparison_id(tip.oid()), cx);
            self.inspected_ref = inspected;
            self.reveal_selected_row(cx);
        } else if self.local.read(cx).has_more() {
            self.local.update(cx, |local, cx| local.load_more(cx));
        } else {
            self.pending_ref_tip = None;
            self.history_notice = Some(format!(
                "{} is not part of the history read from this repository.",
                tip.name()
            ));
            cx.notify();
        }
    }

    /// The reference the reviewer asked to inspect, if any.
    ///
    /// It is stored intent rather than a guess about the selected commit: many
    /// repositories have a local branch and a cached remote-tracking ref on the
    /// same commit, and opening such a repository inspects neither.
    fn inspected_ref(&self) -> Option<&RefTip> {
        self.inspected_ref.as_ref()
    }

    /// Whether `tip` is the branch this checkout has checked out.
    ///
    /// Selecting that branch's tip is not an inspection: it is the worktree's
    /// own state, which the chrome names separately.
    fn is_checked_out(&self, tip: &RefTip, cx: &App) -> bool {
        match self.local.read(cx).summary().map(|summary| summary.head()) {
            Some(HeadState::Branch { name }) => {
                tip.kind() == RefKind::LocalBranch && tip.name() == format!("refs/heads/{name}")
            }
            _ => false,
        }
    }

    /// The comparison the detail region is showing, with its source metadata.
    fn selected_entry(&self, cx: &App) -> Option<SelectedEntry> {
        let id = self.selected.as_ref()?;
        match &self.active {
            Some(ActiveSource::Local) if self.branch.is_some() => Some(SelectedEntry::Branch),
            Some(ActiveSource::Local) => {
                let description = self
                    .local_description
                    .as_ref()
                    .filter(|description| description.commit_comparison() == id)?;
                Some(SelectedEntry::Local(description.clone()))
            }
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()?
                .commit(id)
                .cloned()
                .map(SelectedEntry::Sample),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return None;
                }
                let reviews = host.forge_reviews()?;
                review_source::review_of(&reviews, id).map(|(review, comparison)| {
                    SelectedEntry::Forge {
                        review: review.clone(),
                        comparison: comparison.clone(),
                    }
                })
            }
            None => None,
        }
    }

    /// The active source's title and provenance, for the chrome.
    /// The compact repository → worktree → checked-out-branch breadcrumb.
    ///
    /// Each segment is a real control, not a label: the repository and worktree
    /// segments open their searchable pickers, while the third segment states
    /// the branch actually checked out. A ref being inspected is a separate
    /// fact beside them, so browsing history is never mistaken for checkout.
    fn render_local_context(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (repository, worktree, actual, inspected, can_inspect) = {
            let local = self.local.read(cx);
            let Some(summary) = local.summary() else {
                let name = match local.state() {
                    LocalRepositoryState::Opening { path } => {
                        format!("Opening {}…", display_name(path))
                    }
                    LocalRepositoryState::Failed { path, .. } => display_name(path),
                    _ => NO_REPOSITORY.to_owned(),
                };
                return div()
                    .id("proofread-context")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(name.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(name)
                    .into_any_element();
            };
            // The repository crumb names the shared repository, so it stays the
            // same when the active checkout changes; the worktree crumb names
            // the checkout.
            let repository = summary.repository_name();
            // A bare repository has no checkout; the crumb then repeats the
            // repository name rather than inventing a worktree.
            let worktree = summary.workdir().map_or_else(
                || repository.clone(),
                |directory| {
                    directory.file_name().map_or_else(
                        || repository.clone(),
                        |name| name.to_string_lossy().into_owned(),
                    )
                },
            );
            // A checkout folder named like the repository would only repeat it:
            // the crumb then says what it is, and still opens the checkouts.
            let worktree = if worktree == repository {
                THIS_CHECKOUT.to_owned()
            } else {
                worktree
            };
            // The inspection intent is explicit state, not a guess about the
            // selected commit. When it names the same commit as the checked-out
            // branch it is still shown, because the reviewer asked for it.
            let inspected = self
                .inspected_ref()
                .map(proofread_git::RefTip::display)
                .or_else(|| local.target().map(local_git::ref_display_name));
            let can_inspect = matches!(local.state(), LocalRepositoryState::Open { .. });
            (
                repository,
                worktree,
                local_git::head_label(summary.head()),
                inspected,
                can_inspect,
            )
        };
        // The crumb names the checkout, which a review leaves where it was; while
        // one is open the crumb says so, so "branch main" is not read as the
        // review's branch.
        let actual = if self.branch.is_some() {
            format!("checked out {actual}")
        } else {
            actual
        };
        let label = format!("{repository} · {worktree} · {actual}");
        let mut context = div()
            .id("proofread-context")
            .role(Role::Group)
            .test_support()
            .aria_label(label)
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                Button::new("proofread-crumb-repository")
                    .xsmall()
                    .ghost()
                    .flex_shrink(3.)
                    // Never squeezed out of the band: long names truncate, the
                    // control keeps a usable width.
                    .min_w(rems(2.))
                    .max_w(rems(9.))
                    .label(repository)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_picker(PickerKind::Repository, window, cx);
                    })),
            )
            .child(div().flex_shrink_0().child("›"))
            .child(
                Button::new("proofread-crumb-worktree")
                    .xsmall()
                    .ghost()
                    .flex_shrink(3.)
                    .min_w(rems(2.))
                    .max_w(rems(8.))
                    .label(worktree)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_picker(PickerKind::Worktree, window, cx);
                    })),
            )
            .child(div().flex_shrink_0().child("›"))
            .child(
                div()
                    .id("proofread-repository-head")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(actual.clone())
                    .flex_shrink(1.)
                    // The actual branch is the fact that must stay legible even
                    // when the inspected ref beside it is long. Where it still
                    // does not fit, the middle gives way — `feature/…-alerts` —
                    // and the full name is in the tooltip.
                    .min_w(rems(4.))
                    .max_w(rems(24.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .tooltip({
                        let full = actual.clone();
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                .build(window, cx)
                        }
                    })
                    .child(actual),
            );
        match inspected {
            Some(name) => {
                context = context
                    .child(
                        div()
                            .id("proofread-repository-inspected")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(format!("inspecting {name}"))
                            .flex_shrink(1.)
                            // Priority for the fact the reviewer asked for: "insp…"
                            // alone would not tell inspecting from checked out.
                            .min_w(rems(6.))
                            .max_w(rems(10.))
                            .truncate()
                            .child(format!("inspecting {name}")),
                    )
                    .child(
                        Button::new("proofread-stop-inspecting")
                            .xsmall()
                            .ghost()
                            // Short visible text keeps the band usable at the
                            // minimum window; the accessible name stays explicit.
                            .label("Stop")
                            .accessibility_label("Stop inspecting")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.choose_ref(None, cx);
                            })),
                    );
            }
            None if can_inspect => {
                context = context.child(
                    Button::new("proofread-inspect-ref")
                        .xsmall()
                        .ghost()
                        .label("Inspect ref…")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_picker(PickerKind::Ref, window, cx);
                        })),
                );
            }
            None => {}
        }
        if can_inspect && !compact {
            // Reviewing a branch is a read like inspecting a ref: it compares
            // two pinned revisions and leaves the checkout alone.
            context = context.child(
                Button::new("proofread-compare-branches")
                    .xsmall()
                    .ghost()
                    .flex_shrink_0()
                    .label("Compare…")
                    .accessibility_label("Compare branches")
                    .tooltip_with_action(
                        "Compare two branches without checking either out",
                        &CompareBranches,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.begin_branch_choice(window, cx);
                    })),
            );
            // The one command that may change the repository is named for what
            // it does and is separate from inspecting a ref: Enter in the ref
            // picker keeps inspecting, and this one switches branches.
            let (busy, label) = {
                let local = self.local.read(cx);
                (
                    local.checkout_in_flight(),
                    local.checkout_branch().map_or_else(
                        || "Check out…".to_owned(),
                        |branch| format!("Checking out {branch}…"),
                    ),
                )
            };
            context = context.child(
                Button::new("proofread-checkout-branch")
                    .xsmall()
                    .ghost()
                    .flex_shrink_0()
                    .disabled(busy)
                    .label(label)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_picker(PickerKind::Checkout, window, cx);
                    })),
            );
        }
        context.into_any_element()
    }

    /// Open the standard Kit command picker inside Root's modal focus scope.
    fn open_picker(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker_because(kind, None, window, cx);
    }

    /// Open a picker and say why, when the reviewer asked for something that
    /// needs this choice first.
    fn open_picker_because(
        &mut self,
        kind: PickerKind,
        reason: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == PickerKind::BranchTarget {
            // The Compare chooser lists a branch made since the repository was
            // opened. The checkout picker keeps the list it was opened with.
            self.local.update(cx, |local, cx| local.refresh_catalog(cx));
        }
        let command = cx.new(|cx| CommandState::new(window, cx));
        self.picker = Some(Picker {
            command: command.clone(),
            reason,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| {
                this.render_picker_dialog(view, dialog, kind, cx)
            })
        });
        command.update(cx, |state, cx| state.focus(window, cx));
    }

    /// The canonical, unfiltered model offered to the standard picker.
    fn picker_rows(&self, kind: PickerKind, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        match kind {
            PickerKind::Checkout => self.checkout_rows(cx),
            PickerKind::BranchTarget | PickerKind::BranchFeature => self.branch_rows(kind, cx),
            PickerKind::File => self.file_rows(cx),
            PickerKind::Filter => self.filter_rows(cx),
            PickerKind::Commands => self.command_rows(cx),
            PickerKind::FindingAction => self.finding_action_rows(cx),
            PickerKind::Repository => local
                .repositories()
                .iter()
                .map(|entry| PickerRow {
                    id: format!("proofread-repository/{}", entry.path().display()),
                    label: entry.name().to_owned(),
                    selected: local
                        .summary()
                        .is_some_and(|summary| summary.path() == entry.path()),
                    hint: None,
                    choice: PickerChoice::Repository(entry.path().to_path_buf()),
                })
                .collect(),
            PickerKind::Worktree => {
                let Some(catalog) = local.catalog() else {
                    return Vec::new();
                };
                let current = local.summary().map(|summary| summary.path().to_path_buf());
                catalog
                    .worktrees()
                    .iter()
                    .map(|entry| {
                        let state = entry
                            .head()
                            .map_or_else(|| "unavailable".to_owned(), local_git::head_label);
                        PickerRow {
                            id: format!("proofread-worktree/{}", entry.name()),
                            label: format!("{} · {state}", entry.name()),
                            selected: current.as_deref() == Some(entry.path()),
                            // The catalog's own reason is shown with the row, so
                            // an unavailable checkout is explained before it is
                            // chosen rather than only after a failed attempt.
                            hint: entry.problem().map(str::to_owned),
                            choice: PickerChoice::Worktree {
                                path: entry.path().to_path_buf(),
                                name: entry.name().to_owned(),
                            },
                        }
                    })
                    .collect()
            }
            PickerKind::Ref => {
                let Some(catalog) = local.catalog() else {
                    return Vec::new();
                };
                let actual = local.summary().map_or_else(
                    || "HEAD".to_owned(),
                    |summary| local_git::head_label(summary.head()),
                );
                let mut rows = vec![PickerRow {
                    id: "proofread-ref-head".to_owned(),
                    label: format!("Inspect HEAD · {actual}"),
                    selected: local.target().is_none(),
                    hint: None,
                    choice: PickerChoice::Ref(None),
                }];
                rows.extend(catalog.refs().iter().map(|entry| PickerRow {
                    id: format!("proofread-ref/{}", entry.name()),
                    label: format!(
                        "Inspect {} · {}{}",
                        entry.display(),
                        entry.short_oid(),
                        match entry.kind() {
                            RefKind::RemoteTracking => " · cached remote ref",
                            _ => "",
                        }
                    ),
                    selected: local.target() == Some(entry.name()),
                    hint: None,
                    choice: PickerChoice::Ref(Some(entry.clone())),
                }));
                rows
            }
        }
    }

    /// Every branch a comparison can take as its target or its feature.
    ///
    /// Local branches and locally cached remote-tracking refs are both
    /// offered: a review is a read, so nothing here needs a branch to be
    /// checked out, owned by a worktree, or even a local branch at all. The
    /// feature picker leaves out the target already chosen, because comparing a
    /// branch with itself has nothing to show.
    fn branch_rows(&self, kind: PickerKind, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let Some(catalog) = local.catalog() else {
            return Vec::new();
        };
        let feature = kind == PickerKind::BranchFeature;
        let excluded = self
            .branch_target
            .as_ref()
            .filter(|_| feature)
            .map(RefTip::name);
        // The branch a reviewer most plausibly means comes first, so it is the
        // row Enter takes: the repository's default branch as the target, and
        // the branch that is checked out as the feature. Alphabetical order
        // would offer whatever sorts first, which is often the feature itself.
        let preferred: Option<String> = if feature {
            match local.summary().map(|summary| summary.head()) {
                Some(HeadState::Branch { name }) => Some(format!("refs/heads/{name}")),
                _ => None,
            }
        } else {
            catalog.default_branch().map(str::to_owned)
        };
        let mut tips: Vec<&RefTip> = catalog
            .refs()
            .iter()
            .filter(|tip| Some(tip.name()) != excluded)
            .collect();
        tips.sort_by_key(|tip| Some(tip.name()) != preferred.as_deref());
        tips.into_iter()
            .map(|tip| PickerRow {
                id: format!(
                    "proofread-branch-{}/{}",
                    if feature { "feature" } else { "target" },
                    tip.name()
                ),
                label: format!(
                    "{} {} · {}{}{}",
                    if feature { "Feature" } else { "Target" },
                    tip.display(),
                    tip.short_oid(),
                    match tip.kind() {
                        RefKind::RemoteTracking => " · cached remote ref",
                        _ => "",
                    },
                    match (Some(tip.name()) == preferred.as_deref(), feature) {
                        (true, true) => " · checked out",
                        (true, false) => " · default branch",
                        _ => "",
                    }
                ),
                selected: false,
                hint: None,
                choice: if feature {
                    PickerChoice::BranchFeature(tip.clone())
                } else {
                    PickerChoice::BranchTarget(tip.clone())
                },
            })
            .collect()
    }

    /// The local branches this checkout can switch to.
    ///
    /// Cached remote-tracking refs are deliberately absent: they stay
    /// inspectable in the ref picker, and choosing one never creates a tracking
    /// branch. A branch another existing checkout already holds is listed with
    /// that checkout's name, because choosing it opens that checkout instead of
    /// reassigning the branch.
    fn checkout_rows(&self, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let Some(catalog) = local.catalog() else {
            return Vec::new();
        };
        let current = local.summary().map(|summary| summary.path().to_path_buf());
        catalog
            .refs()
            .iter()
            .filter(|tip| tip.kind() == RefKind::LocalBranch)
            .map(|tip| {
                let owner = catalog.worktrees().iter().find(|entry| {
                    current.as_deref() != Some(entry.path())
                        && entry.head().is_some_and(|head| {
                            matches!(
                                head,
                                HeadState::Branch { name }
                                    if format!("refs/heads/{name}") == tip.name()
                            )
                        })
                });
                let here = local.summary().is_some_and(|summary| {
                    matches!(
                        summary.head(),
                        HeadState::Branch { name }
                            if format!("refs/heads/{name}") == tip.name()
                    )
                });
                PickerRow {
                    id: format!("proofread-checkout/{}", tip.name()),
                    label: format!(
                        "Check out {} · {}{}",
                        tip.display(),
                        tip.short_oid(),
                        if here { " · here" } else { "" }
                    ),
                    selected: here,
                    hint: owner.map(|entry| {
                        format!(
                            "Already checked out in {}; opens that worktree",
                            entry.name()
                        )
                    }),
                    choice: PickerChoice::Checkout(tip.clone()),
                }
            })
            .collect()
    }

    /// Apply one chosen destination.
    fn choose_picker_row(
        &mut self,
        choice: PickerChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            PickerChoice::BranchTarget(tip) => self.choose_branch_target(tip, window, cx),
            PickerChoice::BranchFeature(tip) => self.choose_branch_feature(tip, cx),
            PickerChoice::Repository(path) => self.choose_repository(path, cx),
            PickerChoice::Worktree { path, name } => self.choose_worktree(path, name, cx),
            PickerChoice::Ref(tip) => self.choose_ref(tip, cx),
            PickerChoice::Checkout(tip) => self.choose_checkout(tip, cx),
            PickerChoice::File { id, .. } => self.choose_file(&id, window, cx),
            PickerChoice::Filter(key) => self.choose_file_filter(key, cx),
            PickerChoice::Command(command) => self.run_title_command(command, window, cx),
            PickerChoice::FindingAction { finding, key } => {
                self.run_finding_action(&finding, &key, cx)
            }
        }
    }

    /// The title bar's commands, each by its task and its key, and the sources
    /// the reviewer can switch to.
    fn command_rows(&self, cx: &App) -> Vec<PickerRow> {
        let can_inspect = matches!(
            self.local.read(cx).state(),
            LocalRepositoryState::Open { .. }
        );
        let row = |command: TitleCommand, id: &str, label: &str, selected: bool| PickerRow {
            id: format!("proofread-command/{id}"),
            label: label.to_owned(),
            selected,
            hint: None,
            choice: PickerChoice::Command(command),
        };
        let mut rows = vec![row(
            TitleCommand::OpenPullRequest,
            "open-pull-request",
            &format!("{OPEN_PULL_REQUEST_ACTION} · Ctrl+Shift+P"),
            false,
        )];
        if self.active != Some(ActiveSource::Sample) {
            rows.push(row(
                TitleCommand::OpenSample,
                "open-sample",
                SAMPLE_ACTION,
                false,
            ));
        }
        rows.push(row(
            TitleCommand::CompareBranches,
            "compare-branches",
            "Compare branches · Ctrl+Shift+D",
            false,
        ));
        if can_inspect {
            rows.push(row(
                TitleCommand::CheckoutBranch,
                "checkout-branch",
                "Check out branch… · Ctrl+Shift+C",
                false,
            ));
        }
        for option in self.source_options(cx).unwrap_or_default() {
            rows.push(PickerRow {
                id: format!("proofread-command/{}", option.id),
                label: format!("Source: {}", option.label),
                selected: option.selected,
                hint: None,
                choice: PickerChoice::Command(TitleCommand::Source(option.kind)),
            });
        }
        rows
    }

    fn run_title_command(
        &mut self,
        command: TitleCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            TitleCommand::Source(kind) => self.choose_source(kind, window, cx),
            TitleCommand::OpenPullRequest => self.open_pull_request_dialog(window, cx),
            TitleCommand::OpenSample => self.open_sample(window, cx),
            TitleCommand::CompareBranches => self.begin_branch_choice(window, cx),
            TitleCommand::CheckoutBranch => self.open_picker(PickerKind::Checkout, window, cx),
        }
    }

    /// Check an existing local branch out in the active checkout.
    ///
    /// This is the one command that may change a repository, so it is explicit
    /// and separate from inspecting a ref: what the picker's default Enter does
    /// is unchanged.
    fn choose_checkout(&mut self, tip: proofread_git::RefTip, cx: &mut Context<Self>) {
        self.picker = None;
        // A request that cannot start is answered by the same status line as one
        // that the repository refused; the review on screen is not replaced.
        self.local.update(cx, |local, cx| {
            local.checkout(&tip, cx).ok();
        });
        cx.notify();
    }

    /// Command owns query, filtering, highlighted selection and keyboard/pointer
    /// confirmation. The captured model maps its unfiltered positions to canonical
    /// destinations; an abandoned picker/context cannot confirm in its successor.
    fn render_picker_dialog(
        &self,
        this: Entity<Proofread>,
        dialog: Dialog,
        kind: PickerKind,
        cx: &mut App,
    ) -> Dialog {
        let Some(picker) = &self.picker else {
            return dialog;
        };
        let command = picker.command.clone();
        let owner = command.entity_id();
        let context = self.local.read(cx).context_key();
        let rows = Rc::new(self.picker_rows(kind, cx));
        let items = rows
            .iter()
            .map(|row| {
                let label = row.label.clone();
                let id = row.id.clone();
                let active = row.selected;
                let hint = row.hint.clone();
                let keywords = match &row.choice {
                    PickerChoice::Repository(path) | PickerChoice::Worktree { path, .. } => {
                        path.display().to_string()
                    }
                    PickerChoice::Ref(Some(tip)) => format!("{} {}", tip.name(), tip.short_oid()),
                    PickerChoice::Ref(None) => "HEAD".to_owned(),
                    PickerChoice::Checkout(tip)
                    | PickerChoice::BranchTarget(tip)
                    | PickerChoice::BranchFeature(tip) => {
                        format!("{} {}", tip.name(), tip.short_oid())
                    }
                    PickerChoice::File { search, .. } => search.clone(),
                    PickerChoice::Filter(_)
                    | PickerChoice::Command(_)
                    | PickerChoice::FindingAction { .. } => label.clone(),
                };
                CommandItem::new()
                    .label(label.clone())
                    .keywords([keywords])
                    .checked(active)
                    .child(move |_, cx| {
                        let accessible = match &hint {
                            Some(hint) => format!("{label} · {hint}"),
                            None => label.clone(),
                        };
                        div()
                            .id(id.clone())
                            .test_support()
                            .role(Role::Button)
                            .aria_label(accessible)
                            .aria_toggled(if active {
                                gpui_kit::Toggled::True
                            } else {
                                gpui_kit::Toggled::False
                            })
                            .w_full()
                            .text_sm()
                            .when(active, |this| this.text_color(cx.theme().primary))
                            .child(label.clone())
                            .when_some(hint.clone(), |this, hint| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(hint),
                                )
                            })
                    })
            })
            .collect::<Vec<_>>();
        let empty_message = match kind {
            PickerKind::File => "No changed file matches.".to_owned(),
            PickerKind::Filter => "No file filter matches.".to_owned(),
            PickerKind::Commands => "No command matches.".to_owned(),
            PickerKind::FindingAction => "No finding action matches.".to_owned(),
            PickerKind::Repository => {
                "No visited repository matches. Type a path and choose Open.".to_owned()
            }
            PickerKind::Checkout => self.local.read(cx).catalog_problem().map_or_else(
                || {
                    if self.local.read(cx).catalog().is_none() {
                        "Reading the local branches…".to_owned()
                    } else {
                        "This repository has no other local branch to check out.".to_owned()
                    }
                },
                |problem| format!("The local branches could not be read: {problem}"),
            ),
            _ => self.local.read(cx).catalog_problem().map_or_else(
                || {
                    if self.local.read(cx).catalog().is_none() {
                        "Reading navigation destinations…".to_owned()
                    } else {
                        "No matching destinations.".to_owned()
                    }
                },
                |problem| format!("Navigation destinations could not be read: {problem}"),
            ),
        };
        let confirm_view = this.clone();
        let mut content = div()
            .id("proofread-picker")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            // The dialog holds the keyboard for as long as it is open, and
            // says so with the same outline a focused pane wears.
            .border_2()
            .border_color(cx.theme().primary)
            .rounded_md()
            .p_1()
            .child(
                Command::new(&command)
                    .items(items)
                    .placeholder(kind.placeholder())
                    .max_h(rems(20.))
                    .empty(move |_, _, cx| {
                        div()
                            .id("proofread-picker-empty")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(empty_message.clone())
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(empty_message.clone())
                    })
                    .on_confirm(move |index, window, cx| {
                        let Some(row) = rows.get(index.row) else {
                            return;
                        };
                        let choice = row.choice.clone();
                        confirm_view.update(cx, |view, cx| {
                            if view
                                .picker
                                .as_ref()
                                .is_none_or(|picker| picker.command.entity_id() != owner)
                                || view.local.read(cx).context_key() != context
                            {
                                return;
                            }
                            window.close_dialog(cx);
                            view.choose_picker_row(choice, window, cx);
                        });
                    }),
            );
        if kind == PickerKind::Repository {
            if let Some(reason) = self.picker.as_ref().and_then(|picker| picker.reason) {
                content = content.child(
                    div()
                        .id("proofread-compare-needs-repository")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(reason)
                        .text_sm()
                        .child(reason),
                );
            }
            // Enter reads the path as typed when no visited repository matches
            // it, so typing a path and pressing Enter does what the Open
            // button beside it does.
            let typed = command.clone();
            let opener = this.clone();
            content = content
                .capture_action(move |_: &gpui_kit::base::actions::Confirm, window, cx| {
                    let (matched, path) = {
                        let state = typed.read(cx);
                        (state.matched_count(), state.query(cx).trim().to_owned())
                    };
                    if matched > 0 || path.is_empty() {
                        cx.propagate();
                        return;
                    }
                    window.close_dialog(cx);
                    opener.update(cx, |view, cx| view.open_repository(path, cx));
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Enter opens the highlighted repository, or the path you typed. \
                             Open does the same.",
                        ),
                );
        } else if let Some(problem) = self.local.read(cx).catalog_problem() {
            // A checkout the catalog could not attribute to this repository,
            // or a main checkout it cannot identify, is stated here rather than
            // silently missing from the list.
            content = content.child(
                div()
                    .id("proofread-picker-catalog-problem")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(problem.to_owned())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(problem.to_owned()),
            );
        }
        if kind == PickerKind::File
            && let Some(line) = self.file_filter_picker_line(cx)
        {
            content = content.child(
                div()
                    .id("proofread-picker-filter-summary")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(line.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(line),
            );
        }
        let close = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                this.update(cx, |view, _| view.picker = None);
            }
        };
        let mut footer = gpui_kit::base::h_flex().justify_end().gap_2().child(
            Button::new(if kind == PickerKind::Repository {
                "proofread-repository-cancel"
            } else {
                "proofread-picker-cancel"
            })
            .small()
            .ghost()
            .label("Cancel")
            .on_click(close),
        );
        if kind == PickerKind::Repository {
            let this = this.clone();
            footer = footer.child(
                Button::new("proofread-repository-open")
                    .small()
                    .outline()
                    .label("Open")
                    .on_click(move |_, window, cx| {
                        let path = command.read(cx).query(cx).trim().to_owned();
                        if path.is_empty() {
                            return;
                        }
                        this.update(cx, |view, cx| {
                            if view
                                .picker
                                .as_ref()
                                .is_none_or(|picker| picker.command.entity_id() != owner)
                            {
                                return;
                            }
                            window.close_dialog(cx);
                            view.open_repository(path, cx);
                        });
                    }),
            );
        }
        dialog
            .title(kind.title())
            .child(content)
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, _| {
                    if view
                        .picker
                        .as_ref()
                        .is_some_and(|picker| picker.command.entity_id() == owner)
                    {
                        view.picker = None;
                    }
                });
            })
    }

    fn source_identity(&self, cx: &App) -> (String, Option<SourceProvenance>) {
        match &self.active {
            None => (NO_REPOSITORY.to_owned(), None),
            Some(ActiveSource::Sample) => (
                proofread_sample::SAMPLE_SOURCE_TITLE.to_owned(),
                Some(SourceProvenance::Sample),
            ),
            Some(ActiveSource::Local) => {
                let local = self.local.read(cx);
                let title = match local.state() {
                    LocalRepositoryState::Closed => NO_REPOSITORY.to_owned(),
                    LocalRepositoryState::Opening { path } => display_name(path),
                    LocalRepositoryState::Open { summary, .. } => summary.display_name(),
                    LocalRepositoryState::Failed { path, .. } => display_name(path),
                };
                (title, Some(SourceProvenance::Repository))
            }
            Some(ActiveSource::Forge { provider }) => {
                let title = self
                    .extensions
                    .read(cx)
                    .forge_providers()
                    .iter()
                    .find(|entry| entry.id() == provider)
                    .map(|entry| entry.title().to_owned());
                match title {
                    Some(title) => (title, Some(SourceProvenance::Extension)),
                    None => (
                        format!("{provider} (not loaded)"),
                        Some(SourceProvenance::Extension),
                    ),
                }
            }
        }
    }

    fn render_chrome(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact =
            window.viewport_size().width < TITLEBAR_COMPACT_BELOW.to_pixels(window.rem_size());
        let is_local = self.active == Some(ActiveSource::Local);
        let local_context = is_local.then(|| self.render_local_context(compact, cx));
        let can_compare = is_local
            && matches!(
                self.local.read(cx).state(),
                LocalRepositoryState::Open { .. }
            );
        // A local repository's breadcrumb REPLACES the wordmark: the window
        // title still names the application, and the band's space belongs to
        // the repository, checkout, actual branch, inspected ref, and Stop —
        // the information a reviewer acts on, at every width. Other sources keep
        // the wordmark beside their context.
        let show_title = !is_local && !compact;
        let theme = cx.theme();
        let (context, provenance) = self.source_identity(cx);
        let notice = match provenance {
            Some(SourceProvenance::Sample) => Some(("proofread-sample-notice", SAMPLE_NOTICE)),
            Some(SourceProvenance::Extension) => {
                Some(("proofread-extension-notice", EXTENSION_NOTICE))
            }
            // The local breadcrumb itself is the provenance: repeating "Local
            // repository" beside the repository crumb would only crowd the band.
            _ => None,
        };
        div()
            .id("proofread-titlebar")
            .test_support()
            .flex_shrink_0()
            .h_10()
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.font_family.clone())
            .when(show_title, |this| {
                this.child(
                    div()
                        .id("proofread-title")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(APP_NAME)
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(APP_NAME),
                )
            })
            .when_some(local_context, |this, context| this.child(context))
            .when(!is_local, |this| {
                this.child(
                    div()
                        .id("proofread-context")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(context.to_owned())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(context.to_owned()),
                )
            })
            .when(self.state_unavailable, |this| {
                this.child(
                    div()
                        .id("proofread-state-unavailable")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(STATE_UNAVAILABLE_NOTICE)
                        .text_xs()
                        .text_color(theme.danger)
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(STATE_UNAVAILABLE_NOTICE),
                )
            })
            .when_some(notice, |this, (id, label)| {
                this.child(
                    div()
                        .id(id)
                        .role(Role::Label)
                        .test_support()
                        .aria_label(label)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
            })
            .when_some(self.render_sources(compact, cx), |this, sources| {
                this.child(sources)
            })
            // Compare answers without a repository too: it says why it cannot
            // start and leads to opening one. (A sample or extension review
            // leaves the room to the controls it already needs at the minimum
            // window; the key still answers there.)
            .when(
                !compact && !can_compare && (self.active.is_none() || is_local),
                |this| {
                    this.child(
                    Button::new("proofread-compare-branches")
                        .xsmall()
                        .ghost()
                        .flex_shrink_0()
                        .label("Compare…")
                        .accessibility_label("Compare branches")
                        .tooltip(
                            "Compare two branches · needs an open repository · press Ctrl+Shift+D",
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.begin_branch_choice(window, cx);
                        })),
                )
                },
            )
            .child(div().flex_1().min_w_0())
            // Wide enough, every command has its own button. Narrower, the
            // commands that open or choose something collapse into one
            // "Commands…" button whose chooser names each by its task and key,
            // so nothing is clipped or drawn over another control.
            .when(!compact, |this| {
                this.child(
                    Button::new("proofread-open-pull-request")
                        .label(OPEN_PULL_REQUEST_ACTION)
                        .small()
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_pull_request_dialog(window, cx);
                        })),
                )
                .when(self.active != Some(ActiveSource::Sample), |this| {
                    this.child(
                        Button::new("proofread-open-sample")
                            .label(SAMPLE_ACTION)
                            .small()
                            .flex_shrink_0()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_sample(window, cx)),
                            ),
                    )
                })
            })
            .when(compact, |this| {
                this.child(
                    Button::new("proofread-more-commands")
                        .small()
                        .flex_shrink_0()
                        .label("Commands…")
                        .accessibility_label(
                            "Commands: open a pull request or the sample, compare branches, \
                             check out a branch",
                        )
                        .tooltip("Open a pull request or the sample, compare branches or check out a branch")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_picker(PickerKind::Commands, window, cx);
                        })),
                )
            })
            .child(
                Button::new("proofread-plugins")
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .label("Plugins…")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.extensions
                            .update(cx, |host, cx| host.open_catalog(window, cx));
                    })),
            )
    }

    /// The history list for the active source, or the state that replaces it.
    ///
    /// Loading, empty, and error outcomes sit in this pane, beside the list
    /// they belong to, so waiting is never mistaken for no reviews and a
    /// failure is never mistaken for an empty source.
    fn history_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // A branch review is read through its changed files: they take the
        // place of the history, which stays one disclosure away.
        if self.files_navigator(cx) {
            return self.files_body(window, cx);
        }
        match &self.active {
            None => render_empty_body_with(
                EmptySpec {
                    id: "proofread-history-empty",
                    icon: IconName::FolderOpen,
                    title: HISTORY_EMPTY_TITLE,
                    description: HISTORY_NO_SOURCE_DESCRIPTION,
                },
                "proofread-history-body",
                Some(
                    gpui_kit::base::v_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("proofread-empty-open-repository")
                                .primary()
                                .small()
                                // Not another tab stop: the panes keep their
                                // Tab order, and Ctrl+O is the keyboard path.
                                .tab_stop(false)
                                .label(OPEN_REPOSITORY_ACTION)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_repository_dialog(window, cx);
                                })),
                        )
                        .child(
                            Button::new("proofread-empty-open-sample")
                                .ghost()
                                .small()
                                .tab_stop(false)
                                .label(SAMPLE_ACTION)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.open_sample(window, cx)),
                                ),
                        )
                        .into_any_element(),
                ),
            ),
            Some(ActiveSource::Sample) => match &self.sample {
                Some(review) => {
                    self.comparison_list_body(review_source::sample_sections(review), window, cx)
                }
                None => render_empty_body(
                    EmptySpec {
                        id: "proofread-history-empty",
                        icon: IconName::FolderOpen,
                        title: HISTORY_EMPTY_TITLE,
                        description: HISTORY_EMPTY_DESCRIPTION,
                    },
                    "proofread-history-body",
                ),
            },
            Some(ActiveSource::Local) => match self.follow.as_ref() {
                Some(scope) => {
                    let entity = cx.entity();
                    follow::body(scope, &self.follow_scroll, entity, window, cx)
                }
                None => self.local_history_body(window, cx),
            },
            Some(ActiveSource::Forge { provider }) => {
                let provider = provider.clone();
                let (declared, title, failure, selected, reviews, opening) = {
                    let host = self.extensions.read(cx);
                    let providers = host.forge_providers();
                    let declared = providers.iter().find(|entry| entry.id() == provider);
                    (
                        declared.is_some(),
                        declared
                            .map(|entry| entry.title().to_owned())
                            .unwrap_or_else(|| provider.clone()),
                        host.forge_failure(),
                        host.forge_selected(),
                        host.forge_reviews(),
                        host.forge_is_opening(),
                    )
                };
                if !declared {
                    return history_message(
                        "proofread-forge-unloaded",
                        &format!(
                            "The plugin that supplied {provider} is no longer loaded. \
                             Open the built-in sample review to continue."
                        ),
                        true,
                        true,
                        cx,
                    );
                }
                if failure.is_some()
                    || selected.as_deref() != Some(provider.as_str())
                    || reviews.is_none()
                {
                    return self.forge_request_notice(&provider, &title, failure, opening, cx);
                }
                let reviews = reviews.expect("checked above");
                if reviews.is_empty() {
                    return history_message(
                        "proofread-forge-empty",
                        &format!("{title} supplied no reviews."),
                        false,
                        false,
                        cx,
                    );
                }
                self.comparison_list_body(review_source::forge_sections(&reviews), window, cx)
            }
        }
    }

    /// The history region for the local repository.
    ///
    /// Every outcome lives in this region: opening, an empty or unborn
    /// repository, a path that is not a repository, a page that could not be
    /// read, and the commits themselves. Each says what happened and what the
    /// user can do next, and none of them replaces the rest of the window.
    fn local_history_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        enum LocalView {
            Opening(String),
            Failed {
                path: String,
                problem: String,
            },
            /// A checkout whose `HEAD` names no commit and whose other refs
            /// hold none either.
            Unborn {
                name: String,
                head: String,
            },
            Ready {
                rows: usize,
                has_more: bool,
                problem: Option<String>,
                notice: Option<String>,
            },
            Closed,
        }
        let view = {
            let local = self.local.read(cx);
            match local.state() {
                LocalRepositoryState::Closed => LocalView::Closed,
                LocalRepositoryState::Opening { path } => {
                    LocalView::Opening(path.display().to_string())
                }
                LocalRepositoryState::Failed { path, problem } => LocalView::Failed {
                    path: path.display().to_string(),
                    problem: problem.clone(),
                },
                LocalRepositoryState::Open {
                    history,
                    has_more,
                    problem,
                    summary,
                    ..
                } => {
                    // "No commits yet" is an answer about the repository, not
                    // about `HEAD`: an orphaned checkout whose other refs still
                    // hold history must show that history instead.
                    if history.is_empty() && !*has_more && local.is_unborn() {
                        LocalView::Unborn {
                            name: summary.display_name(),
                            head: local_git::head_label(summary.head()),
                        }
                    } else {
                        LocalView::Ready {
                            rows: history.len(),
                            has_more: *has_more,
                            problem: problem
                                .clone()
                                .map(|problem| format!("{}: {problem}", summary.display_name())),
                            notice: self
                                .history_notice
                                .clone()
                                .or_else(|| local.notice().map(str::to_owned)),
                        }
                    }
                }
            }
        };
        match view {
            LocalView::Closed => render_empty_body(
                EmptySpec {
                    id: "proofread-history-empty",
                    icon: IconName::FolderOpen,
                    title: HISTORY_EMPTY_TITLE,
                    description: HISTORY_EMPTY_DESCRIPTION,
                },
                "proofread-history-body",
            ),
            LocalView::Opening(path) => history_message(
                "proofread-repository-opening",
                &format!("Opening {path}…"),
                false,
                false,
                cx,
            ),
            LocalView::Failed { path, problem } => history_message(
                "proofread-repository-unusable",
                &format!("{path} could not be opened as a Git repository: {problem}"),
                true,
                true,
                cx,
            ),
            LocalView::Unborn { name, head } => history_message(
                "proofread-repository-unborn",
                &format!(
                    "{name} has no commits yet ({head}). Commit something in Git, or open another repository."
                ),
                false,
                true,
                cx,
            ),
            LocalView::Ready {
                rows,
                has_more,
                problem,
                notice,
            } => {
                if let Some(problem) = problem {
                    return history_message(
                        "proofread-history-problem",
                        &format!("The next page of history could not be read. {problem}"),
                        true,
                        true,
                        cx,
                    );
                }
                if rows == 0 {
                    return history_message(
                        "proofread-repository-loading",
                        "Reading this repository's history…",
                        false,
                        false,
                        cx,
                    );
                }
                self.local_graph_body(rows, has_more, notice, window, cx)
            }
        }
    }

    /// The virtualized commit graph of the open repository.
    ///
    /// Only the rows in view are built, so a long history costs the same per
    /// frame as a short one. Every row is both a graph cell and a commit, and
    /// the row's identity is the commit's, so paging and re-rendering cannot
    /// move the graph away from the commits it describes.
    fn local_graph_body(
        &self,
        rows: usize,
        has_more: bool,
        notice: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
        // One gutter for the whole loaded history: a row's subject must not move
        // because its commit happens to use fewer lanes than another.
        let gutter_lanes = self
            .local
            .read(cx)
            .graph_rows()
            .iter()
            .map(crate::graph::GraphRow::lanes)
            .max()
            .unwrap_or(1);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(vec![size(px(0.), row_height); rows]);
        let scroll = self.history_scroll.clone();
        let entity = cx.entity();
        let list = v_virtual_list(
            entity,
            "proofread-commit-list",
            sizes,
            move |this, range, window, cx| {
                let on_select: history::SelectHandler =
                    Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                        this.select_comparison(id.clone(), cx)
                    }));
                let local = this.local.read(cx);
                let entries = local.history_entries();
                let graph = local.graph_rows();
                let selected = this.selected.clone();
                let mut built = Vec::with_capacity(range.len());
                for index in range {
                    let (Some(entry), Some(graph_row)) = (entries.get(index), graph.get(index))
                    else {
                        continue;
                    };
                    built.push(history::commit_row(
                        entry,
                        graph_row,
                        gutter_lanes,
                        selected.as_ref() == Some(&entry.comparison_id()),
                        on_select.clone(),
                        window,
                        cx,
                    ));
                }
                built
            },
        )
        .track_scroll(&scroll);
        // The one write the workspace can perform says where it is: a running
        // checkout, and afterwards what it could not do. Both live in the region
        // they affect rather than in a transient overlay.
        let (checkout_busy, checkout_notice) = {
            let local = self.local.read(cx);
            (
                local.checkout_branch().map(str::to_owned),
                local.checkout_notice().map(str::to_owned),
            )
        };
        let trailing =
            (has_more || notice.is_some() || checkout_busy.is_some() || checkout_notice.is_some())
                .then(|| {
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when_some(notice, |this, notice| {
                            this.child(
                                div()
                                    .id("proofread-navigation-problem")
                                    .role(Role::Alert)
                                    .test_support()
                                    .aria_label(notice.clone())
                                    .text_xs()
                                    .text_color(theme.danger)
                                    .child(notice),
                            )
                        })
                        .when_some(checkout_busy, |this, branch| {
                            this.child(
                                div()
                                    .id("proofread-checkout-busy")
                                    .role(Role::Status)
                                    .test_support()
                                    .aria_label(format!("Checking out {branch}…"))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("Checking out {branch}…")),
                            )
                        })
                        .when_some(checkout_notice, |this, notice| {
                            this.child(
                                div()
                                    .id("proofread-checkout-notice")
                                    .role(Role::Alert)
                                    .test_support()
                                    .aria_label(notice.clone())
                                    .text_xs()
                                    .text_color(theme.danger)
                                    .child(notice),
                            )
                        })
                        .when(has_more, |this| {
                            this.child(
                                Button::new("proofread-history-more")
                                    .small()
                                    .outline()
                                    .label("Load more commits")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.local.update(cx, |local, cx| local.load_more(cx));
                                    })),
                            )
                        })
                        .into_any_element()
                });
        div()
            .id("proofread-history-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(div().flex().flex_1().min_w_0().min_h_0().child(list))
            .children(trailing)
            .into_any_element()
    }

    /// The review outline a grouping plugin supplies, when one is available.
    ///
    /// It sits above whichever list is the navigator — the comparisons of a
    /// source, or the changed files of a branch review — so a plugin's groups
    /// stay reachable in both.
    pub(super) fn groups_outline(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let grouping = self.extensions.read(cx).grouping_state();
        if !grouping.is_available() {
            return None;
        }
        let member = self.group_member_spec(cx);
        let step_member = cx
            .listener(|this, delta: &isize, window, cx| this.step_group_member(*delta, window, cx));
        let step_member =
            move |delta: isize, window: &mut Window, cx: &mut App| step_member(&delta, window, cx);
        Some(groups::review_groups(
            GroupsSpec {
                state: &grouping,
                selected: self.selected_group.as_ref(),
                problem: self.group_problem.as_deref(),
                member: member.as_ref(),
                focus: &self.groups_focus,
                keyboard: self.groups_focus.contains_focused(window, cx),
            },
            cx.listener(|this, id: &GroupId, window, cx| this.select_group(id, window, cx)),
            step_member,
            cx,
        ))
    }

    /// The scrolling comparison list of one source.
    fn comparison_list_body(
        &self,
        sections: Vec<ReviewSection>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.comparison_list_body_with(sections, None, window, cx)
    }

    /// The comparison list, with an optional region-owned control after it.
    fn comparison_list_body_with(
        &self,
        sections: Vec<ReviewSection>,
        trailing: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("proofread-history-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(self.groups_outline(window, cx))
            .child(
                div()
                    .id("proofread-history-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(history::comparison_list(
                        &sections,
                        self.selected.as_ref(),
                        cx.listener(|this, id: &ComparisonId, _, cx| {
                            this.select_comparison(id.clone(), cx)
                        }),
                        cx,
                    ))
                    .children(trailing),
            )
            .into_any_element()
    }

    fn render_history_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files_navigator(cx);
        let body = self.history_body(window, cx);
        // The pane keeps its job — choose the next thing to read — and names the
        // scope it is choosing from, so a narrowed list is never mistaken for the
        // whole repository.
        let title = if files {
            self.files_pane_title(cx)
        } else if self.follow.is_some() {
            follow::PANE_TITLE.to_owned()
        } else {
            HISTORY_PANE_TITLE.to_owned()
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-history-pane",
                header_id: "proofread-history-header",
                title: title.into(),
                focus: &self.history_focus,
                inner: &self.groups_focus,
                key_context: if files {
                    FILES_KEY_CONTEXT
                } else {
                    HISTORY_KEY_CONTEXT
                },
                trailing: (!files).then(|| {
                    // The command belongs to the region it changes, so it sits
                    // in this pane's heading. It is deliberately not another
                    // tab stop: the pane's Tab order stays "history, then
                    // detail", and the command's keyboard path is the
                    // workspace-wide `OpenRepository` action (Ctrl-O), which the
                    // window binds and handles.
                    Button::new("proofread-open-repository")
                        .xsmall()
                        .ghost()
                        .tab_stop(false)
                        .label(OPEN_REPOSITORY_ACTION)
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_repository_dialog(window, cx);
                        }))
                        .into_any_element()
                }),
            },
            body,
            window,
            cx,
        )
        // The changed-file list's commands: the same file and change steps the
        // diff owns, so they work from whichever pane has the keyboard.
        .on_action(cx.listener(|this, _: &ShowPreviousFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowFirstFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_first_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowLastFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_last_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowPreviousChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_change(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_change(cx))
        }))
        .on_action(cx.listener(|this, _: &MarkReviewedAndNext, _, cx| {
            this.mark_reviewed_and_next(cx);
        }))
        .on_action(cx.listener(|this, _: &UnmarkReviewed, _, cx| this.unmark_reviewed(cx)))
        .on_action(cx.listener(|this, _: &ToggleKeys, _, cx| {
            this.detail.update(cx, |detail, cx| detail.toggle_keys(cx))
        }))
        .on_action(cx.listener(|this, _: &FocusDiff, window, cx| {
            // The diff's own body, not the pane around it: the arrow, page and
            // Home/End keys scroll the body only while it holds the focus.
            this.detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx));
        }))
        .on_action(
            cx.listener(|this, _: &SelectPreviousRefTip, _, cx| this.select_ref_tip(false, cx)),
        )
        .on_action(cx.listener(|this, _: &SelectNextRefTip, _, cx| this.select_ref_tip(true, cx)))
        .on_action(
            cx.listener(|this, _: &SelectPreviousCommit, _, cx| this.select_previous_commit(cx)),
        )
        .on_action(cx.listener(|this, _: &SelectNextCommit, _, cx| this.select_next_commit(cx)))
        .on_action(cx.listener(|this, _: &SelectFirstCommit, _, cx| this.select_first_commit(cx)))
        .on_action(cx.listener(|this, _: &SelectLastCommit, _, cx| this.select_last_commit(cx)))
        .on_action(
            cx.listener(|this, _: &SelectPreviousGroup, window, cx| {
                this.step_group(-1, window, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &SelectNextGroup, window, cx| this.step_group(1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &SelectFirstGroup, window, cx| {
            this.select_edge_group(false, window, cx)
        }))
        .on_action(cx.listener(|this, _: &SelectLastGroup, window, cx| {
            this.select_edge_group(true, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &ShowPreviousGroupMember, window, cx| {
                this.step_group_member(-1, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &ShowNextGroupMember, window, cx| {
            this.step_group_member(1, window, cx)
        }))
    }

    fn render_detail_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.selected_entry(cx) {
            Some(entry) => div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.render_resume_notice(cx))
                .child(self.render_metadata(&entry, cx))
                .children(self.render_revision_notices(cx))
                .children(self.render_finding_notice(cx))
                .children(self.render_analyzer_status(cx))
                .children(self.render_draft_panel(window, cx))
                .children(self.render_discussion_notice(cx))
                .child(self.comparison_region(window))
                // The plugin is an independent bounded region: approving one
                // adds it below the comparison rather than replacing it.
                .child(self.plugin_slot.clone())
                .into_any_element(),
            // The region's own state — preparing a comparison, or reporting one
            // that could not be prepared — is shown even before its metadata
            // exists: the empty state would otherwise hide a real failure.
            None if self.detail.read(cx).has_status() => div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.render_resume_notice(cx))
                .children(self.render_draft_panel(window, cx))
                .child(self.comparison_region(window))
                .child(self.plugin_slot.clone())
                .into_any_element(),
            None => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.render_resume_notice(cx))
                .children(self.render_draft_panel(window, cx))
                .child(render_empty_body(
                    EmptySpec {
                        id: "proofread-detail-empty",
                        icon: IconName::FileText,
                        title: DETAIL_EMPTY_TITLE,
                        description: DETAIL_EMPTY_DESCRIPTION,
                    },
                    "proofread-detail-body",
                ))
                .child(self.plugin_slot.clone())
                .into_any_element(),
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-detail-pane",
                header_id: "proofread-detail-header",
                title: DETAIL_PANE_TITLE.into(),
                focus: &self.detail_focus,
                inner: &self.draft_focus,
                key_context: DETAIL_KEY_CONTEXT,
                trailing: (self.follow.is_some() || self.detail.read(cx).has_comparison())
                    .then(|| self.render_detail_commands(cx)),
            },
            body,
            window,
            cx,
        )
        .on_action(cx.listener(|this, _: &ShowPreviousFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowPreviousChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_change(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_change(cx))
        }))
        .on_action(cx.listener(|this, _: &MarkReviewedAndNext, _, cx| {
            this.mark_reviewed_and_next(cx);
        }))
        .on_action(cx.listener(|this, _: &UnmarkReviewed, _, cx| this.unmark_reviewed(cx)))
        .on_action(cx.listener(|this, _: &ToggleKeys, _, cx| {
            this.detail.update(cx, |detail, cx| detail.toggle_keys(cx))
        }))
        .on_action(cx.listener(|this, _: &FocusFileList, window, cx| {
            this.focus_file_list(window, cx);
        }))
    }

    /// The detail pane's commands: the file scope and the comparison tool.
    ///
    /// Both act on what this pane shows, so both sit in its heading. The file
    /// scope's control names the act it performs, and its state is visible: it
    /// is offered only when the pane really is showing a file of a local
    /// repository, and while the scope is open the same place offers the way
    /// back instead.
    fn render_detail_commands(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let following = self.follow.is_some();
        let showing = self.detail.read(cx).has_comparison();
        let can_follow = !following
            && self.branch.is_none()
            && self.active == Some(ActiveSource::Local)
            && showing
            && self.detail.read(cx).selected_file_path().is_some();
        // One control, two states: the scope is open or it is not, and the same
        // place says which. It is an icon button because the heading band also
        // carries the comparison tool choice and must keep it usable at the
        // minimum window; its tooltip and accessible name state the command in
        // words, and the fuller "Return to review" control is in the scope's own
        // band. A selected state, not colour alone, marks the open scope.
        let scope = Button::new("proofread-follow-file")
            .icon(gpui_kit::component::Icon::new(IconName::ListTree))
            .xsmall()
            .ghost()
            .flex_shrink_0()
            .selected(following)
            .accessibility_label(if following {
                "Return to review"
            } else {
                "Follow this file"
            })
            .tooltip(if following {
                "Return to the comparison and position you left"
            } else {
                "Show this file's history across commits"
            })
            .disabled(!following && !can_follow)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if this.follow.is_some() {
                    this.return_to_review(cx);
                } else {
                    this.follow_selected_file(window, cx);
                }
            }));
        div()
            .id("proofread-detail-commands")
            .flex()
            .items_center()
            .gap_2()
            .child(scope)
            .children(self.draft_button(cx))
            .children(self.discussion_button(cx))
            .when(showing, |this| this.child(self.render_comparison_tools(cx)))
            .into_any_element()
    }

    /// The comparison-tool selection surface in the detail header.
    ///
    /// The built-in text tool is always present, so the workspace works with no
    /// plugin. A loaded plugin's contributions appear beside it and are
    /// selected explicitly; choosing one asks the host to compute the current
    /// comparison, and choosing text returns to the built-in presentation.
    fn render_comparison_tools(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (tools, selection) = {
            let host = self.extensions.read(cx);
            (host.comparison_tools(), host.comparison_selection())
        };

        let mut group = ButtonGroup::new("proofread-comparison-tools")
            .compact()
            .outline()
            .child(
                Button::new("proofread-comparison-tool-text")
                    .xsmall()
                    .label("Text")
                    .tooltip("Show the changes as text, with the built-in comparison tool")
                    .selected(selection == ComparisonToolSelection::Text)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.extensions.update(cx, |host, cx| {
                            host.select_comparison_tool(ComparisonToolSelection::Text, cx)
                        });
                    })),
            );
        for tool in tools {
            let id = tool.id().to_owned();
            let selected = selection.contribution() == Some(tool.id());
            group = group.child(
                Button::new(format!("proofread-comparison-tool/{id}"))
                    .xsmall()
                    .label(tool.title().to_owned())
                    .tooltip(format!(
                        "Show the changes with the {} comparison tool",
                        tool.title()
                    ))
                    .selected(selected)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let id = id.clone();
                        this.extensions.update(cx, |host, cx| {
                            host.select_comparison_tool(
                                ComparisonToolSelection::Plugin { contribution: id },
                                cx,
                            )
                        });
                    })),
            );
        }
        div()
            .id("proofread-comparison-tool-selector")
            .role(Role::Group)
            .test_support()
            .aria_label("Comparison tool")
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("proofread-comparison-tool-label")
                    .test_support()
                    .aria_label("Show as")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Show as"),
            )
            .child(group)
            .into_any_element()
    }

    /// The comparison region, with the height floor it keeps when a plugin
    /// slot shares the detail pane.
    fn comparison_region(&self, window: &Window) -> impl IntoElement {
        let _ = window;
        div()
            .id("proofread-comparison-region")
            .test_support()
            .flex()
            .flex_col()
            .flex_grow_1()
            .flex_shrink_0()
            .flex_basis(DETAIL_COMPARISON_MIN_HEIGHT)
            // The comparison is the primary surface: it keeps at least half of
            // the pane body whatever the plugin views below it ask for; they
            // give way first.
            .min_h(gpui_kit::relative(DETAIL_COMPARISON_SHARE))
            .overflow_hidden()
            .child(self.detail.clone())
    }

    /// The source selector: the built-in sample plus any loaded forge
    /// provider, activated by pointer or keyboard like every other command.
    ///
    /// The selector exists only when an extension contributes an alternative
    /// source, so the workspace without a plugin looks exactly as before.
    /// The sources the reviewer can switch between, or `None` while the active
    /// source is the only one there is.
    fn source_options(&self, cx: &App) -> Option<Vec<SourceOption>> {
        let active_provider = match &self.active {
            Some(ActiveSource::Forge { provider }) => Some(provider.clone()),
            _ => None,
        };
        // A provider is a source the reviewer can browse only when it lists
        // reviews; one that only opens an address is shown while it is the
        // source on screen, so the selector still says where the review is from.
        let providers: Vec<_> = self
            .extensions
            .read(cx)
            .forge_providers()
            .into_iter()
            .filter(|provider| {
                provider.supports(proofread_extensions::ForgeCapability::List)
                    || active_provider.as_deref() == Some(provider.id())
            })
            .collect();
        let repository = self
            .local
            .read(cx)
            .summary()
            .map(proofread_git::RepositorySummary::repository_name);
        let failed = match self.local.read(cx).state() {
            LocalRepositoryState::Failed { path, .. } => Some(display_name(path)),
            _ => None,
        };
        let repository = repository.or(failed);
        if providers.is_empty() && repository.is_none() {
            return None;
        }
        // While the repository itself is the active source and no extension
        // offers another one, the breadcrumb is the source indicator and the
        // sample action stands beside it: a second repository/sample bank would
        // only repeat them and crowd the band.
        if providers.is_empty() && self.active == Some(ActiveSource::Local) {
            return None;
        }
        let mut options = Vec::new();
        if let Some(name) = repository {
            options.push(SourceOption {
                id: "proofread-source-repository".to_owned(),
                label: name,
                selected: self.active == Some(ActiveSource::Local),
                kind: SourceKind::Repository,
            });
        }
        options.push(SourceOption {
            id: "proofread-source-sample".to_owned(),
            label: "Sample review".to_owned(),
            selected: self.active == Some(ActiveSource::Sample),
            kind: SourceKind::Sample,
        });
        for provider in providers {
            let id = provider.id().to_owned();
            options.push(SourceOption {
                id: format!("proofread-source-forge/{id}"),
                label: provider.title().to_owned(),
                selected: active_provider.as_deref() == Some(id.as_str()),
                kind: SourceKind::Forge(id),
            });
        }
        Some(options)
    }

    fn choose_source(&mut self, kind: SourceKind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            SourceKind::Repository => self.select_repository_source(window, cx),
            SourceKind::Sample => self.select_sample_source(window, cx),
            SourceKind::Forge(id) => self.select_forge_source(&id, window, cx),
        }
    }

    fn render_sources(&self, compact: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let options = self.source_options(cx)?;
        let mut group = ButtonGroup::new("proofread-sources").compact().outline();
        for option in options {
            let kind = option.kind.clone();
            group = group.child(
                Button::new(gpui_kit::ElementId::Name(option.id.into()))
                    .xsmall()
                    .label(option.label)
                    .selected(option.selected)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.choose_source(kind.clone(), window, cx);
                    })),
            );
        }
        Some(
            div()
                .id("proofread-source-selector")
                .role(Role::Group)
                .test_support()
                .aria_label("Source")
                .flex()
                .items_center()
                .gap_2()
                .when(!compact, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Source"),
                    )
                })
                .child(group)
                .into_any_element(),
        )
    }

    /// The selected entry's metadata band.
    fn render_metadata(&self, entry: &SelectedEntry, cx: &mut Context<Self>) -> AnyElement {
        match entry {
            SelectedEntry::Sample(commit) => self.render_sample_metadata(commit, cx),
            SelectedEntry::Forge { review, comparison } => {
                let unsupported = self.revision_check_unsupported_by(cx);
                let file_problem = self.detail.read(cx).selected_file_id().and_then(|file| {
                    self.extensions
                        .read(cx)
                        .forge_file_problem(comparison.id(), &file)
                });
                let commits = self.description_open.then(|| self.commits_view(cx));
                render_forge_metadata(
                    review,
                    comparison,
                    self.description_open,
                    commits,
                    unsupported.as_deref(),
                    file_problem,
                    cx,
                )
            }
            SelectedEntry::Local(description) => {
                let state = self.band_state(cx);
                render_commit_metadata(description, &state, cx)
            }
            SelectedEntry::Branch => match &self.branch {
                Some(branch) => branch::render_branch_band(branch, cx),
                None => div().into_any_element(),
            },
        }
    }

    /// The selected sample commit's metadata and its comparison target.
    fn render_sample_metadata(&self, commit: &SampleCommit, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let metadata = commit.metadata();
        let comparison = commit.comparison();
        let target = format!(
            "{} → {}",
            comparison.original().label(),
            comparison.modified().label()
        );
        div()
            .id("proofread-commit-metadata")
            .role(Role::Group)
            .test_support()
            .aria_label(metadata.subject().to_owned())
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .id("proofread-commit-id")
                            .test_support()
                            .aria_label(metadata.short_id().to_owned())
                            .child(metadata.short_id().to_owned()),
                    )
                    .child(
                        div()
                            .id("proofread-commit-attribution")
                            .test_support()
                            .aria_label(format!(
                                "{} · {}",
                                metadata.author(),
                                metadata.authored_at()
                            ))
                            .child(format!(
                                "{} · {}",
                                metadata.author(),
                                metadata.authored_at()
                            )),
                    ),
            )
            .child(
                div()
                    .id("proofread-commit-subject")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(metadata.subject().to_owned())
                    .text_sm()
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(metadata.subject().to_owned()),
            )
            .child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(metadata.body().to_owned())
                    // The full message keeps its own overflow at narrow pane
                    // widths rather than pushing the comparison/plugin floors
                    // outside the minimum-height window.
                    .min_h_0()
                    .child(
                        div()
                            .max_h_12()
                            .overflow_y_scrollbar()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(metadata.body().to_owned()),
                    ),
            )
            .child(
                div()
                    .id("proofread-comparison-target")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(target.clone())
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(target),
            )
            .into_any_element()
    }

    fn render_workspace(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Pane geometry is expressed in rems so it follows the application's
        // base font; the split itself owns clamping and distribution.
        let rem = window.rem_size();
        // A fixed sidebar keeps its chosen width across compositor resizes,
        // but must still leave the detail pane reachable in a smaller window.
        // This is a live layout bound, never a new persisted preference.
        let history_max = (window.viewport_size().width - DETAIL_MIN_WIDTH.to_pixels(rem))
            .max(HISTORY_MIN_WIDTH.to_pixels(rem));
        // In a branch review the diff is the work: a window too narrow to keep
        // the file list beside a diff of useful width gives the list's column to
        // the diff. The files are not lost — the picker and its command list the
        // same ones — so this is a different presentation, not a missing one.
        if self.files_navigator(cx) && !self.files_pane_fits(window) {
            return div()
                .id("proofread-workspace")
                .test_support()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(self.render_detail_pane(window, cx))
                .into_any_element();
        }
        div()
            .id("proofread-workspace")
            .test_support()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                h_resizable("proofread-split")
                    .with_state(&self.split)
                    // A finished pointer drag is the reviewer's layout decision,
                    // and the only moment a width is replaced and written: a
                    // width this window had to clamp is not the reviewer's.
                    .on_resize(
                        cx.listener(|this, state: &Entity<ResizableState>, window, cx| {
                            let width = state.read(cx).sizes().first().copied().unwrap_or_default();
                            this.commit_pane_width(width, window, cx);
                        }),
                    )
                    .child(
                        resizable_panel()
                            .size(self.effective_history_width(window).to_pixels(rem))
                            // Keep the reviewer's width when the compositor
                            // configures the window after its first frame. Kit
                            // still allows dragging this fixed panel's handle.
                            .fixed()
                            .size_range(HISTORY_MIN_WIDTH.to_pixels(rem)..history_max)
                            .child(self.render_history_pane(window, cx)),
                    )
                    .child(
                        resizable_panel()
                            .size_range(DETAIL_MIN_WIDTH.to_pixels(rem)..Pixels::MAX)
                            .child(self.render_detail_pane(window, cx)),
                    ),
            )
            .into_any_element()
    }

    /// The keyboard must not be left with an element that has gone (a button
    /// of a plugin that was unloaded, a control of a panel that closed):
    /// with nothing in the workspace focused, no workspace command can be
    /// reached. A dialog or sheet that is open keeps the keyboard it holds.
    /// An element that has only just been drawn is not in the tree of the
    /// frame before, so the focus has to be outside the workspace in two
    /// frames running before it is taken back.
    fn take_back_stray_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outside = !window.has_active_dialog(cx)
            && !window.has_active_sheet(cx)
            && window.focused(cx).is_some()
            && !self.root_focus.contains_focused(window, cx);
        if outside && self.focus_outside_seen {
            self.focus_outside_seen = false;
            if self.files_navigator(cx) && !self.files_pane_fits(window) {
                self.detail_focus.focus(window, cx);
            } else {
                self.history_focus.focus(window, cx);
            }
        } else if outside {
            self.focus_outside_seen = true;
            cx.notify();
        } else {
            self.focus_outside_seen = false;
        }
    }
}

impl Render for Proofread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The file list gives its column to the diff in a narrow window. The
        // keyboard must not stay with a pane that is no longer drawn: with no
        // focused element in the window, no workspace command could be reached.
        if self.files_navigator(cx)
            && !self.files_pane_fits(window)
            && self.history_focus.is_focused(window)
        {
            self.detail_focus.focus(window, cx);
        }
        self.take_back_stray_keyboard(window, cx);
        // Where the file list or the picker is the navigator, each file says
        // for itself that it has no text diff.
        let listed = self.files_navigator(cx);
        self.detail
            .update(cx, |detail, _| detail.set_files_listed(listed));
        // The draft follows the review on screen. Whatever changed the review —
        // a read finishing, a source arriving, a mode — the next frame opens the
        // right draft, so no path that shows a review can forget to.
        if self.findings_are_stale(cx) {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.sync_findings(cx)));
        }
        if self.discussion_is_stale(cx) {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.sync_discussion(cx)));
        }
        if self.coverage_is_stale(cx) {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.sync_coverage(cx)));
        }
        let theme = cx.theme();
        div()
            .id("proofread-window")
            .test_support()
            .track_focus(&self.root_focus)
            .key_context(WORKSPACE_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &OpenRepository, window, cx| {
                this.open_repository_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenPullRequest, window, cx| {
                this.open_pull_request_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FollowFile, window, cx| {
                this.follow_selected_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReturnToReview, _, cx| {
                this.return_to_review(cx);
            }))
            .on_action(cx.listener(|this, _: &LoadMoreHistory, _, cx| {
                if this.active == Some(ActiveSource::Local) {
                    this.local.update(cx, |local, cx| local.load_more(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ChooseWorktree, window, cx| {
                this.open_picker(PickerKind::Worktree, window, cx);
            }))
            .on_action(cx.listener(|this, _: &InspectRef, window, cx| {
                this.open_picker(PickerKind::Ref, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CompareBranches, window, cx| {
                this.begin_branch_choice(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleBranchMode, _, cx| {
                this.toggle_branch_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleReviewContext, _, cx| {
                this.toggle_review_context(cx);
            }))
            .on_action(cx.listener(|this, _: &GoToFile, window, cx| {
                this.open_file_picker(window, cx);
            }))
            .on_action(cx.listener(|this, _: &WriteLineFinding, window, cx| {
                this.write_on_line(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &WriteFileFinding, window, cx| {
                this.write_on_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &WriteComparisonFinding, window, cx| {
                this.write_on_comparison(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCoverage, _, cx| {
                this.toggle_coverage(cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::ToggleDiscussion, window, cx| {
                    this.toggle_discussion(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &crate::ShowNextThread, window, cx| {
                this.step_thread(1, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::ShowPreviousThread, window, cx| {
                    this.step_thread(-1, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &crate::ReplyToThread, window, cx| {
                this.reply_to_thread(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::RefreshDiscussion, _, cx| {
                this.refresh_discussion(cx);
            }))
            .on_action(cx.listener(|this, _: &UpdateReview, _, cx| {
                this.update_review(cx);
            }))
            .on_action(cx.listener(|this, _: &CheckForNewRevisions, _, cx| {
                this.check_for_revisions(true, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SubmitReview, window, cx| {
                this.open_submission(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenAnalyzers, window, cx| {
                this.open_analyzers(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenRuns, window, cx| {
                this.open_runs(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::OpenFindingActions, window, cx| {
                    this.open_finding_action_picker(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &crate::OpenFileFilter, window, cx| {
                this.open_file_filter_picker(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenHandoff, window, cx| {
                this.open_handoff(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::ShowPublications, window, cx| {
                    this.open_publications(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleDraft, window, cx| {
                this.toggle_draft(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDraft, window, cx| {
                this.close_draft(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CheckoutBranch, window, cx| {
                if this.local.read(cx).summary().is_some() {
                    this.open_picker(PickerKind::Checkout, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &SelectPreviousParent, _, cx| this.step_parent(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectNextParent, _, cx| this.step_parent(1, cx)))
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_chrome(window, cx))
            .child(self.render_workspace(window, cx))
    }
}

/// What the commit band says about the selected commit's comparison.
enum LocalBandState {
    /// The comparison on screen is this baseline's; `None` is the empty tree a
    /// root commit is compared with.
    Ready(Option<ComparisonParent>),
    /// This parent's comparison is being prepared.
    Preparing(ComparisonParent),
    /// This baseline's comparison could not be read; nothing is displayed.
    Unavailable(Option<ComparisonParent>),
}

/// The comparison the detail region is showing, with the metadata its source
/// supplied for it.
enum SelectedEntry {
    Sample(SampleCommit),
    Forge {
        review: ReviewMetadata,
        comparison: Comparison,
    },
    /// One commit of the open local repository, as the adapter described it.
    Local(CommitDescription),
    /// The branch comparison the workspace is reading instead of a commit.
    Branch,
}

/// What the review header says when the source declared no file mode, so that
/// "no lines changed" is not taken for the whole truth about a file.
pub(crate) const MODES_UNKNOWN: &str =
    "File modes are not known for this review, so a mode-only change cannot be identified.";

/// A review source's identity and context, above the comparison it supplied.
///
/// This is the common detail band for extension-supplied reviews: the review's
/// identity, context, and the explicit snapshot pair are displayed, and the
/// comparison below them is drawn by the same detail region as any other.
fn render_forge_metadata(
    review: &ReviewMetadata,
    comparison: &Comparison,
    description_open: bool,
    commits: Option<commits::CommitsView>,
    check_unsupported_by: Option<&str>,
    file_problem: Option<String>,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let check = check_button(check_unsupported_by, cx);
    let theme = cx.theme();
    let target = format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    );
    let has_description = !review.description().is_empty();
    // The revisions the review compares are its identity, so they are always
    // shown; the author's long description is one disclosure away.
    div()
        .id("proofread-review-metadata")
        .role(Role::Group)
        .test_support()
        .aria_label(review.title().to_owned())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-review-title")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(review.title().to_owned())
                        .min_w_0()
                        .flex_1()
                        .flex_basis(px(0.))
                        .line_clamp(2)
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(review.title().to_owned()),
                )
                .child(
                    div()
                        .id("proofread-review-id")
                        .test_support()
                        .flex_shrink_0()
                        .aria_label(review.id().as_str().to_owned())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(review.id().as_str().to_owned()),
                )
                .child(
                    div()
                        .id("proofread-review-context")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(review.context().to_owned())
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(review.context().to_owned()),
                )
                .child(check)
                .child(
                    Button::new("proofread-review-description-toggle")
                        .xsmall()
                        .ghost()
                        .flex_shrink_0()
                        .label("Context")
                        .selected(description_open)
                        .aria_expanded(description_open)
                        .accessibility_label("Description and commits of the pull request")
                        .tooltip_with_action(
                            if description_open {
                                "Hide the description and commits"
                            } else {
                                "Show the description and commits"
                            },
                            &ToggleReviewContext,
                            Some(WORKSPACE_KEY_CONTEXT),
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.toggle_review_context(cx)
                        })),
                ),
        )
        .child(
            // The revisions and the comparison they make share one line: the
            // diff below is the work, and this is only what it is about. Each
            // revision shows its short id; the whole identity is its accessible
            // name and its tooltip, so what is read is exactly what it names.
            div()
                .flex()
                .items_center()
                .gap_x_3()
                .min_w_0()
                .when(!review.revisions().is_empty(), |this| {
                    this.child(
                        div()
                            .id("proofread-review-revisions")
                            .role(Role::Group)
                            .test_support()
                            .aria_label("Revisions")
                            .flex()
                            .flex_shrink_0()
                            .gap_x_3()
                            .children(review.revisions().iter().map(|revision| {
                                let slug = revision.role().to_ascii_lowercase().replace(' ', "-");
                                let full = format!(
                                    "{} {} · {}",
                                    revision.role(),
                                    revision.revision().name(),
                                    revision.revision().id()
                                );
                                let shown = format!(
                                    "{} {} · {}",
                                    revision.role(),
                                    revision.revision().name(),
                                    revision.revision().short_id()
                                );
                                let tip = full.clone();
                                div()
                                    .id(format!("proofread-review-revision/{slug}"))
                                    .role(Role::Label)
                                    .test_support()
                                    .aria_label(full)
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                                    .child(shown)
                            })),
                    )
                })
                .child(
                    div()
                        .id("proofread-comparison-target")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(target.clone())
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(target),
                ),
        )
        .when_some(file_problem, |this, problem| {
            this.child(
                div()
                    .id("proofread-file-read-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .text_xs()
                    .text_color(theme.danger)
                    .child(problem),
            )
        })
        .when_some(comparison.files_note().map(str::to_owned), |this, note| {
            // What the source says about how complete the file list is, beside
            // the files: not the refusal of a review too large to open.
            this.child(
                div()
                    .id("proofread-files-note")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(note.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note),
            )
        })
        .when(!comparison.modes_known(), |this| {
            this.child(
                div()
                    .id("proofread-modes-unknown")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(MODES_UNKNOWN)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(MODES_UNKNOWN),
            )
        })
        .when(has_description && description_open, |this| {
            // The author's own words, kept whole and readable: long text
            // scrolls inside its own bounded area instead of pushing the
            // files out of view.
            this.child(
                div()
                    .id("proofread-review-description")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(review.description().to_owned())
                    .min_h_0()
                    .child(
                        div()
                            .max_h(rems(9.))
                            .overflow_y_scrollbar()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(review.description().to_owned()),
                    ),
            )
        })
        .when_some(commits, |this, commits| {
            // The commits follow the description, in the same disclosure.
            this.child(commits::render_commits(&commits, cx))
        })
        .into_any_element()
}

/// The header's command to look for a newer revision of the review on screen.
///
/// A provider that cannot say where the review is now cannot be checked: the
/// control stays, unavailable, and says whose limit that is.
pub(crate) fn check_button(unsupported_by: Option<&str>, cx: &mut Context<Proofread>) -> Button {
    if let Some(title) = unsupported_by {
        return Button::new("proofread-revision-check")
            .xsmall()
            .ghost()
            .flex_shrink_0()
            .label("Check")
            .disabled(true)
            .accessibility_label(format!("Check for new revisions, not supported by {title}"))
            .tooltip(format!(
                "{title} cannot say whether this pull request moved, so Proofread cannot check \
                 for a newer revision."
            ));
    }
    Button::new("proofread-revision-check")
        .xsmall()
        .ghost()
        .flex_shrink_0()
        .label("Check")
        .accessibility_label("Check for new revisions")
        .tooltip_with_action(
            "Look for a newer revision of this review. Nothing on screen changes.",
            &crate::CheckForNewRevisions,
            Some(WORKSPACE_KEY_CONTEXT),
        )
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_for_revisions(true, cx)))
}

/// One history-pane message: loading, empty, a failure, or recovery.
fn history_message(
    id: &'static str,
    text: &str,
    alert: bool,
    recover: bool,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let mut column = div()
        .id(id)
        .role(if alert { Role::Alert } else { Role::Status })
        .test_support()
        .aria_label(text.to_owned())
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap_2()
        .p_3()
        .text_xs()
        .text_color(if alert {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(div().min_w_0().whitespace_normal().child(text.to_owned()));
    if recover {
        column = column.child(
            Button::new("proofread-forge-recover")
                .small()
                .outline()
                .label(SAMPLE_ACTION)
                .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
        );
    }
    div()
        .id("proofread-history-body")
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scrollbar()
        .child(column)
        .into_any_element()
}

/// The identity and focus contract of one workspace pane.
struct PaneSpec<'a> {
    pane_id: &'static str,
    header_id: &'static str,
    title: gpui_kit::SharedString,
    /// The focus handle this pane owns as a tab stop.
    focus: &'a FocusHandle,
    /// A region inside the pane that draws its own outline while it holds the
    /// keyboard, so the pane does not claim the keyboard as well.
    inner: &'a FocusHandle,
    /// The key context the pane's commands dispatch in.
    key_context: &'static str,
    /// A region-owned control bank at the trailing edge of the heading band.
    trailing: Option<gpui_kit::AnyElement>,
}

/// One pane: a heading band and a body owned by `body`.
fn render_pane(
    spec: PaneSpec<'_>,
    body: impl IntoElement,
    window: &Window,
    cx: &App,
) -> impl gpui_kit::StatefulInteractiveElement + IntoElement {
    let theme = cx.theme();
    let has_keyboard =
        spec.focus.contains_focused(window, cx) && !spec.inner.contains_focused(window, cx);
    div()
        .id(spec.pane_id)
        .role(Role::Region)
        .test_support()
        .track_focus(spec.focus)
        .tab_stop(true)
        // The pane that has the keyboard wears an inset outline in the
        // foreground-strength `primary`. The border is always reserved (clear
        // at rest), so focusing never shifts content, and being inside the
        // pane's own box no clipping ancestor can cut it off. Anything inside
        // the pane holding the keyboard (the diff's body, a button) means the
        // pane has it.
        .border_2()
        .border_color(if has_keyboard {
            theme.primary
        } else {
            gpui_kit::transparent_black()
        })
        .key_context(spec.key_context)
        .aria_label(spec.title.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id(spec.header_id)
                .role(Role::Heading)
                .test_support()
                .aria_label(spec.title.clone())
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_8()
                .px_3()
                .border_b_1()
                .border_color(theme.border)
                .font_family(theme.font_family.clone())
                .text_sm()
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(spec.title))
                .child(div().flex_1())
                .when_some(spec.trailing, |this, trailing| this.child(trailing)),
        )
        .child(body)
}

/// The identity and copy of one pane's empty state.
struct EmptySpec {
    id: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
}

/// One pane body holding only its centred empty state.
fn render_empty_body(spec: EmptySpec, body_id: &'static str) -> gpui_kit::AnyElement {
    render_empty_body_with(spec, body_id, None)
}

/// An empty state that also offers the commands that leave it.
fn render_empty_body_with(
    spec: EmptySpec,
    body_id: &'static str,
    actions: Option<gpui_kit::AnyElement>,
) -> gpui_kit::AnyElement {
    div()
        .id(body_id)
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .id(spec.id)
                .role(Role::Group)
                .test_support()
                .aria_label(spec.title)
                .flex()
                .flex_1()
                .min_w_0()
                .child(
                    Empty::new()
                        .header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(gpui_kit::component::Icon::new(spec.icon)),
                                )
                                .title(EmptyTitle::new().child(spec.title))
                                .description(EmptyDescription::new().child(spec.description)),
                        )
                        .when_some(actions, |this, actions| {
                            this.content(EmptyContent::new().child(actions))
                        }),
                ),
        )
        .into_any_element()
}

/// The metadata band for a commit read from a repository.
///
/// It is the same band the sample review uses — identity, attribution, subject,
/// full message, and the explicit comparison target — so both sources read
/// alike. A long message scrolls inside the band rather than clipping the
/// comparison below it.
///
/// A commit with more than one parent also offers the parent choices here: the
/// target line above them names the comparison being shown, the one being
/// prepared, or the one that could not be read, and each choice is the parent's
/// own identity rather than a position in a list.
fn render_commit_metadata(
    description: &CommitDescription,
    state: &LocalBandState,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let metadata = description.metadata();
    let theme = cx.theme();
    let target = match state {
        LocalBandState::Ready(baseline) => format!(
            "{} → {}",
            baseline
                .as_ref()
                .map_or_else(|| "Empty tree".to_owned(), ComparisonParent::label),
            metadata.short_id()
        ),
        LocalBandState::Preparing(parent) => {
            format!("{} → {}", parent.label(), metadata.short_id())
        }
        LocalBandState::Unavailable(baseline) => format!(
            "{} → {} · not available",
            baseline
                .as_ref()
                .map_or_else(|| "Empty tree".to_owned(), ComparisonParent::label),
            metadata.short_id()
        ),
    };
    let body = metadata.body().to_owned();
    // A short message is laid out at its natural height. A long one gets a
    // region of its own with a definite height, so it scrolls instead of
    // growing the band: the line naming the comparison's baseline below it must
    // keep its own line, and the comparison keeps the surplus height.
    let message_region = if body.lines().count() <= 2 {
        div()
            .id("proofread-commit-message-region")
            .test_support()
            .flex_shrink_0()
            .child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(body.clone())
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(body.clone()),
            )
            .into_any_element()
    } else {
        div()
            .id("proofread-commit-message-region")
            .test_support()
            .flex_shrink_0()
            .h_16()
            .overflow_y_scrollbar()
            .child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(body.clone())
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(body.clone()),
            )
            .into_any_element()
    };
    // Every line of this band keeps its own height: the band never shrinks its
    // children, so neither the attribution nor the comparison's baseline can be
    // clipped to a few glyph pixels when the detail pane is short.
    let mut band = div()
        .id("proofread-commit-metadata")
        .role(Role::Group)
        .test_support()
        .aria_label(metadata.subject().to_owned())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .min_w_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .id("proofread-commit-id")
                        .test_support()
                        .flex_shrink_0()
                        .aria_label(metadata.short_id().to_owned())
                        .child(metadata.short_id().to_owned()),
                )
                .child(
                    div()
                        .id("proofread-commit-attribution")
                        .test_support()
                        .min_w_0()
                        .flex_shrink_1()
                        .truncate()
                        .aria_label(format!(
                            "{} · {}",
                            metadata.author(),
                            metadata.authored_at()
                        ))
                        .child(format!(
                            "{} · {}",
                            metadata.author(),
                            metadata.authored_at()
                        )),
                ),
        )
        .child(
            div()
                .id("proofread-commit-subject")
                .role(Role::Heading)
                .test_support()
                .flex_shrink_0()
                .aria_label(metadata.subject().to_owned())
                .text_sm()
                .font_medium()
                .text_color(theme.foreground)
                .child(metadata.subject().to_owned()),
        );
    if !body.is_empty() {
        band = band.child(message_region);
    }
    band = band.child(
        div()
            .id("proofread-comparison-target")
            .role(Role::Label)
            .test_support()
            .flex_shrink_0()
            .aria_label(target.clone())
            .truncate()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(target),
    );
    if description.parents().len() > 1 {
        band = band.child(render_parent_choices(description, state, cx));
    }
    band.into_any_element()
}

/// One choice per parent of a merge, in the commit's own parent order.
///
/// The comparison a commit starts from is its first parent; the other parents
/// are alternatives it really has. A commit with one parent or none renders no
/// choices at all, so no surface presents an enabled control that cannot do
/// anything.
fn render_parent_choices(
    description: &CommitDescription,
    state: &LocalBandState,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let commit = description.commit_comparison().clone();
    // The choice marked current is the comparison on screen, or the one being
    // prepared while it loads. A failed read leaves no choice current: nothing
    // of it is on screen.
    let current = match state {
        LocalBandState::Ready(baseline) => baseline.as_ref(),
        LocalBandState::Preparing(parent) => Some(parent),
        LocalBandState::Unavailable(_) => None,
    }
    .map(|parent| parent.oid().to_owned());
    let mut choices = ButtonGroup::new("proofread-parents").compact().outline();
    for parent in description.parents() {
        let chosen = current.as_deref() == Some(parent.oid());
        let name = format!(
            "Compare with parent {} of {} · {}",
            parent.position(),
            parent.parent_count(),
            parent.short_oid()
        );
        let pick = parent.clone();
        choices = choices.child(
            Button::new(identity::parent_choice(&commit, parent.oid()))
                .xsmall()
                .label(format!("{} {}", parent.position(), parent.short_oid()))
                .selected(chosen)
                .accessibility_label(name)
                .tooltip(parent.label())
                .on_click(cx.listener(move |this, _, _, cx| this.select_parent(&pick, cx))),
        );
    }
    div()
        .id("proofread-parent-choices")
        .role(Role::Group)
        .test_support()
        .aria_label("Comparison parent")
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().flex_shrink_0().child("Compare with"))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_x_scrollbar()
                .child(choices),
        )
        .into_any_element()
}

/// The last component of a path, for naming a directory the user chose.
fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
