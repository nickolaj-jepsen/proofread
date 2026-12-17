//! The production Proofread window view.
//!
//! The window is a compact review workspace: a chrome band naming the current
//! context, a subordinate history pane, and a detail pane that receives the
//! surplus width. Opening the built-in sample review fills both panes, and an
//! approved plugin draws in one bounded band below that comparison. Nothing
//! here creates a repository or forge command that cannot work yet.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    clipboard::Clipboard,
    command::{Command, CommandGroup, CommandItem, CommandState},
    dialog::{Dialog, DialogEntrance},
    empty::{
        Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant,
        EmptyTitle,
    },
    kbd::Kbd,
    resizable::{ResizableState, h_resizable, resizable_panel},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, Render, Role,
    ScrollStrategy, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px, rems, size,
};
use proofread_comparison::BranchComparisonMode;
use proofread_comparison::PinnedRevision;
use proofread_extensions::{ExtensionHost, ExtensionSources, GroupingState, PluginSlot};
use proofread_git::{
    BranchRequest, CommitDescription, ComparisonBase, ComparisonParent, HISTORY_PAGE_SIZE,
    HeadState, RefKind, RefTip, commit_comparison_id,
};
use proofread_git::{FILE_HISTORY_LIMIT, FileHistoryEntry, FileHistoryPage, FileHistoryPath};
use proofread_review::{
    Comparison, ComparisonId, FileId, GroupId, ReviewGroup, ReviewMetadata, ReviewSet,
};
use proofread_review_id::{ReviewKey, ReviewSource, SourceProvenance};
use proofread_sample::{SampleCommit, SampleReview};

use crate::branch::{self, BranchReview};
use crate::close_guard::CloseGuard;
use crate::coverage::{Coverage, CoverageStore};
use crate::findings::Findings;
use crate::follow::{self, FollowOrigin, FollowScope};
use crate::groups::{self, GroupMemberSpec, GroupsSpec};
use crate::host::RepositoryLocation;
use crate::identity;
use crate::local_git::uncommitted::HistoryRow;
use crate::local_git::{self, LocalGit, LocalGitEvent, LocalRepositoryState};
use crate::review_source::{self, ActiveSource};
use crate::state::StateStore;
use crate::tools;
use proofread_repository_session::KnownRepository;
use proofread_ui_reader::detail::{ChangeTotals, DetailPosition, ReadingChoices, ReviewDetail};
use proofread_ui_reader::files;
use proofread_ui_repositories::history;
use proofread_ui_repositories::history::ReviewSection;
use proofread_workspace_store::{SavedRepository, SavedWorkspace, SavedWorktree};

mod analyzers;
mod column;
mod commands;
mod commit_page;
mod commits;
mod composer;
mod coverage;
mod discussion;
mod file_filters;
mod finding_actions;
mod findings;
mod findings_tab;
mod finish;
mod finish_handoff;
mod finish_handoff_window;
mod finish_history;
mod finish_panel;
mod loading;
mod narrow;
mod open_remote;
mod open_repository;
mod open_review;
mod plugin_runs;
mod pull_request;
mod range;
mod reader_plugins;
mod reading;
mod remote_sides;
mod resume;
mod review_header;
mod review_menu;
mod review_since;
mod revision_read;
mod revisions;
mod runs;
mod sidebar;
mod switcher;
mod uncommitted;
mod visits;
mod waiting;
use crate::{
    APP_NAME, ClearRange, DETAIL_COMPARISON_MIN_HEIGHT, DETAIL_COMPARISON_SHARE, DETAIL_MIN_WIDTH,
    ExtendRangeDown, ExtendRangeUp, FILES_KEY_CONTEXT, HISTORY_INITIAL_WIDTH, HISTORY_KEY_CONTEXT,
    HISTORY_MIN_WIDTH, OpenReviewMenu, ReviewSelection, SelectFirstCommit, SelectFirstGroup,
    SelectLastCommit, SelectLastGroup, SelectNextCommit, SelectNextGroup, SelectNextRefTip,
    SelectPreviousCommit, SelectPreviousGroup, SelectPreviousRefTip, ShowNextGroupMember,
    ShowPreviousGroupMember, ToggleReviewContext,
};
use crate::{FocusDiff, FocusFileList, ShowFirstFile, ShowLastFile};
use column::{ColumnTab, NameFilter};
pub(crate) use commands::open_palette_in_active_window;
use discussion::DiscussionState;
use open_review::OpenReview;
use proofread_ui_reader::{DETAIL_KEY_CONTEXT, WORKSPACE_KEY_CONTEXT};
use pull_request::AccountDialog;
use sidebar::SidebarState;
use switcher::ReviewsState;

/// The workspace context shown while no review source is open.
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
    "Compare branches needs a repository. Open one here, then choose Compare branches… again.";

const HISTORY_PANE_TITLE: &str = "Commits";
const HISTORY_EMPTY_TITLE: &str = "No commits yet";
const HISTORY_EMPTY_DESCRIPTION: &str =
    "Open the sample review to explore the workspace with sample commits.";
/// The empty workspace's own copy: a repository is the first step for local
/// work, and the sample is a way to look around first.
const HISTORY_NO_SOURCE_DESCRIPTION: &str = "Open a repository (Ctrl+O) to review your own changes, or compare two of its branches. The sample review is a way to look around first.";

const DETAIL_PANE_TITLE: &str = "Details";
const DETAIL_EMPTY_TITLE: &str = "No commit selected";
const DETAIL_EMPTY_DESCRIPTION: &str =
    "Select a commit in Commits to review its message and changes.";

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
    /// The command palette: every command by its task name and its key.
    Commands,
    /// A plugin's action on one private finding.
    FindingAction,
    /// The address of a pull request to review without a local clone.
    PullRequest,
    /// The reviews in progress on this device.
    Reviews,
}

impl PickerKind {
    fn title(self) -> &'static str {
        match self {
            Self::Repository => "Switch repository",
            Self::Worktree => "Worktree",
            Self::Ref => "Inspect ref",
            Self::Checkout => "Check out branch",
            Self::BranchTarget => "Compare branches: choose the target",
            Self::BranchFeature => "Compare branches: choose the feature",
            Self::File => "Go to file",
            Self::Filter => "Filter the changed files",
            Self::Commands => "Commands",
            Self::FindingAction => "Finding actions",
            Self::PullRequest => "Review pull request",
            Self::Reviews => "Reviews",
        }
    }

    /// What Enter does to the highlighted row, as the footer says it.
    fn confirm_verb(self) -> &'static str {
        match self {
            Self::Repository | Self::Worktree | Self::Reviews => "Open",
            Self::Ref => "Inspect",
            Self::Checkout => "Check out",
            Self::BranchTarget | Self::BranchFeature => "Choose",
            Self::File => "Go to",
            Self::Filter => "Apply",
            Self::Commands | Self::FindingAction => "Run",
            Self::PullRequest => "Review",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Repository => "Search visited repositories, or type a path",
            Self::Worktree => "Search existing worktrees",
            Self::Ref => "Search local branches and cached remote refs",
            Self::Checkout => "Search the local branches of this checkout",
            Self::BranchTarget => "Search for the target branch",
            Self::BranchFeature => "Search for the feature branch",
            Self::File => "Search the changed files by name or path",
            Self::Filter => "Search the file filters by name or plugin",
            Self::Commands => "Type a command",
            Self::FindingAction => "Search the finding actions by name, plugin or finding",
            Self::PullRequest => "Paste the link to a pull request",
            Self::Reviews => "Search reviews, pull requests and branches",
        }
    }
}

/// What choosing the picker's row at a position does.
type ChooseRow = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Retain one standard picker interaction owner for its whole modal lifetime.
struct Picker {
    kind: PickerKind,
    command: Entity<CommandState>,
    /// Why the picker was opened, when the reviewer asked for something else
    /// first: the picker says it, so nothing happens silently.
    reason: Option<&'static str>,
    /// Why the typed text could not be used, for a picker that takes typed text.
    problem: Option<String>,
    /// The repositories offered in place of a folder that did not open, with
    /// the text that named it, which they stay listed under.
    nearby: Option<(proofread_git::Nearby, String)>,
}

/// One destination a picker offers.
struct PickerRow {
    /// A stable identity derived from the destination, never a list position.
    id: String,
    /// The row's accessible name, which states the navigation it performs.
    label: String,
    /// Whether this destination is the context currently displayed.
    selected: bool,
    /// Why a listed checkout cannot be used, when the catalog said so; or the
    /// row's second line.
    hint: Option<String>,
    /// The heading the row is listed under, when the picker groups its rows.
    group: Option<&'static str>,
    /// One word at the row's end for where it stands.
    badge: Option<Badge>,
    choice: PickerChoice,
}

/// The word at the end of a picker row, and whether it asks for the reader.
#[derive(Clone)]
struct Badge {
    words: String,
    loud: bool,
}

/// What choosing a row does. It navigates; it never checks anything out.
#[derive(Clone)]
enum PickerChoice {
    /// Open this repository (its last active checkout in this session).
    Repository(RepositoryLocation),
    /// Choose a folder in the system's dialog and open it.
    Browse,
    /// Ask for a host and a path on it.
    Remote,
    /// Open a repository offered for a folder that did not open; `typed` is
    /// the text that named the folder, which the row stays listed under.
    Nearby {
        path: std::path::PathBuf,
        typed: String,
    },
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
    /// Run a command of the palette.
    Command(commands::CommandChoice),
    /// Replace the window's review with this one.
    Review(ReviewKey),
    /// Open the pull request at this address, which was waiting for a review.
    WaitingPullRequest(String),
    /// Review this local branch against the repository's default branch, or
    /// return to that review when there is one.
    ReviewBranch(proofread_git::RefTip),
    /// Run this registered command, as the palette would.
    Run(&'static str),
    /// Connect an account with this forge provider, then read what is waiting.
    ConnectAccount(String),
    /// Ask a plugin's action about one finding.
    FindingAction {
        finding: proofread_review::FindingId,
        key: String,
    },
}

/// One source the reviewer can switch to.
struct SourceOption {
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

struct ResolvedGroupMember {
    comparison: ComparisonId,
    file: Option<FileId>,
    label: String,
}

/// A fingerprint of one review, so the grouping provider is asked again only
/// when the source or its comparisons actually change.
fn groups_fingerprint(source: &ReviewSource, comparisons: &[Comparison]) -> String {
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
/// It owns the repository's side of the window (history, refs, file following,
/// the selected comparison) and composes the review on screen, whose state is
/// one [`OpenReview`]. The retained Diff state belongs to [`ReviewDetail`]. It also composes the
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
    /// The repository sidebar: its width, whether it is collapsed, and where
    /// its keyboard cursor is.
    sidebar: SidebarState,
    waiting: waiting::WaitingState,
    /// Keyboard ownership of the list column.
    history_focus: FocusHandle,
    /// Keyboard ownership of the detail pane.
    detail_focus: FocusHandle,
    /// Everything that belongs to the review on screen, apart from the
    /// repository: replaced or dropped as one unit.
    review: OpenReview,
    /// The comparison detail region and its retained Diff state.
    detail: Entity<ReviewDetail>,
    /// Takes what the host learned about a reply in flight.
    _reply_observer: Subscription,
    /// Takes what the host learned about a review in flight.
    _submit_observer: Subscription,
    _filter_observer: Subscription,
    _action_observer: Subscription,
    /// Takes what the format learned about the handoff in preparation.
    _handoff_observer: Subscription,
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
    /// Which opening of a review this is, counted across every attach and
    /// detach so a result from an earlier one is never taken for this one's,
    /// even when the review key and the pinned revisions are the same.
    visit: u64,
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
    /// The provider whose review's plugin work was dropped when the provider
    /// was turned off, so one unload drops it once.
    comparison_work_dropped_for: Option<String>,
    /// The local-repository capability: what is open and what is being read.
    local: Entity<LocalGit>,
    /// The searchable picker that is open, if one is.
    picker: Option<Picker>,
    /// A named folder being read before it replaces what the window shows.
    opening_repository: Option<open_repository::OpeningRepository>,
    /// The "Connect account" dialog, while it is open.
    account: Option<AccountDialog>,
    /// The "Remote repository" form, while it is open.
    remote: Option<open_remote::RemoteForm>,
    /// The history list's retained scroll position. The virtualized list renders
    /// only the rows in view, so keyboard selection must be able to scroll to a
    /// row that does not exist yet.
    history_scroll: VirtualListScrollHandle,
    /// The history list's row sizes, one per commit of the whole history. Kept
    /// between frames because a long history makes the list long: it is built
    /// again only when the history's length or the row height changes.
    history_sizes: RefCell<Rc<Vec<Size<Pixels>>>>,
    /// The changed-file list's retained scroll position: the same need as the
    /// history list's, for the list that is the navigator of a branch review.
    files_scroll: VirtualListScrollHandle,
    /// The text field that narrows the Files view by name.
    name_filter: NameFilter,
    /// The file row the list was last scrolled to. The selection can move from
    /// the list, the diff's own commands or the picker, so the list reveals the
    /// selected row whenever it differs from this, and leaves the reviewer's own
    /// scrolling alone otherwise.
    files_revealed: std::cell::Cell<Option<usize>>,
    /// The folders of the file tree the reviewer closed, by path. A folder that
    /// holds the file on show is listed open whatever this says.
    closed_folders: std::collections::HashSet<String>,
    /// The reference the reviewer explicitly asked to inspect.
    ///
    /// Inspection is an intent, not an inference: a clone whose `origin/main`
    /// and `main` name one commit would otherwise look like an inspected remote
    /// ref the moment the repository opened. Only ref-tip navigation sets this,
    /// and any ordinary commit selection clears it.
    inspected_ref: Option<RefTip>,
    /// The ref last revealed (from the sidebar or by stepping through tips).
    /// Unlike [`Self::inspected_ref`] it outlives a plain click on a commit,
    /// so the Review menu of a commit clicked after a reveal still uses that
    /// ref's branch first (D6). The next reveal replaces it and another
    /// repository or checkout forgets it.
    revealed_ref: Option<RefTip>,
    /// Which branches hold the commit the Review menu is for.
    holding: Vec<review_menu::HoldingRead>,
    /// The pull request found for a branch this session, by provider,
    /// repository and branch.
    pull_answers: HashMap<(String, String, String), review_menu::PullLook>,
    /// How pull requests' heads and local tips differ, by the repository the
    /// count was read in, the head and the tip: the same commit ids are not
    /// there in every clone, so a repository on another host answers for
    /// itself alone.
    pull_ahead: HashMap<review_menu::PullAheadKey, review_menu::PullAhead>,
    /// Where a range of commits selected in the history starts; it ends at
    /// the selected row. See [`range`].
    range_anchor: Option<ComparisonId>,
    /// The range's review the main area shows or is reading under the
    /// range's summary, in place of the commit the range ends on.
    range_diff: Option<BranchRequest>,
    /// What each branch with a reviewed history gained since that review.
    since: review_since::SinceReads,
    /// What the selected history row holds, so the keyboard can be put inside
    /// it to open its menu.
    row_menu_focus: FocusHandle,
    /// The menu open on a history row or the Review button, if any: tooltips
    /// are not drawn while it is, and the row it is about is marked.
    open_menu: Option<review_menu::OpenMenu>,
    /// How many menus have opened, so a menu closing late never clears the
    /// one that replaced it.
    menu_generation: u64,
    /// A ref tip the user asked for whose row has not been read yet. Further
    /// pages are read until it arrives, so navigating to a cached ref never
    /// selects a different commit instead.
    pending_ref_tip: Option<RefTip>,
    /// The ref the sidebar asked to reveal: it is marked even when it is the
    /// checked-out branch, which stepping through tips does not mark.
    sidebar_reveal: Option<String>,
    /// The commit row a sidebar reveal just landed on, pulsed for a moment.
    reveal_pulse: Option<ComparisonId>,
    pulse_generation: u64,
    /// A tip to reveal once the whole graph has replaced a ref scope.
    /// This window's worktree row was clicked before its refs were read.
    pending_head_reveal: bool,
    /// What the history region last refused to do, if it refused anything.
    history_notice: Option<String>,
    /// A quiet note that revealing a hidden ref turned its eye back on: the
    /// ref's full name and the words its sidebar row shows.
    eye_note: Option<(String, String)>,
    /// The selected commit's own facts, so its band is shown even while its
    /// comparison is being prepared or after one failed.
    local_description: Option<CommitDescription>,
    /// The uncommitted changes last selected, shown while they still are.
    uncommitted: Option<uncommitted::UncommittedView>,
    /// The files being kept for a review that was asked for.
    keeping_uncommitted: Option<Task<()>>,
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
    /// The sides of a remote review that were left unloaded and are being read.
    remote_sides: remote_sides::RemoteSides,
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
    /// The checkout the state file recorded as active at start, and where it
    /// is, kept as the active one while it has not opened.
    restored_active: Option<(RepositoryLocation, SavedWorktree)>,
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
    /// Whether the checkout that is being reopened must leave a resumed pull
    /// request on screen when it arrives.
    keep_forge_through_restore: bool,
    /// The reviews this device holds work for, and the one the title bar names.
    reviews: ReviewsState,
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
        let remote_hosts = std::sync::Arc::new(proofread_remote_client::RemoteHosts::new(
            crate::ssh_connector(),
        ));
        Self::with_sources_and_state(sources, None, None, remote_hosts, window, cx)
    }

    /// Create the root view with explicit extension sources and workspace state.
    ///
    /// This is the composition seam [`crate::open_with_state`] uses. With a
    /// `start` repository, as named on the command line, that folder is opened
    /// in place of the review the last run left on screen.
    pub(crate) fn with_sources_and_state(
        sources: ExtensionSources,
        state: Option<StateStore>,
        start: Option<crate::host::RepositoryLocation>,
        remote_hosts: std::sync::Arc<proofread_remote_client::RemoteHosts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root_focus = cx.focus_handle();
        // Ctrl+K reaches this window's palette from wherever the keyboard is.
        commands::register_palette_target(window, cx);
        let sidebar_focus = cx.focus_handle().tab_stop(true);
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
            let tools = std::sync::Arc::clone(&tools);
            let intents = reader_plugins::plugin_intents(&extensions);
            cx.new(|cx| ReviewDetail::new(tools, intents, cx))
        };
        reader_plugins::push_reader_plugin_inputs(&detail, &extensions, Default::default(), cx);
        let detail_subscription = cx.subscribe_in(&detail, window, |this, _, event, window, cx| {
            this.on_detail_event(event, window, cx);
        });
        let detail_observer = cx.observe(&detail, |this, _, cx| {
            this.note_review(cx);
            this.advance_file_filter(cx);
            this.read_shown_forge_file(cx);
            this.read_shown_remote_sides(cx);
            // The comparison arrives after the workspace last drew the bar's
            // follow control: draw it again when what it should show changed.
            if this.follow_control(cx) != this.detail.read(cx).follow() {
                cx.notify();
            }
        });
        let local = cx.new(|cx| LocalGit::with_remote_hosts(tools, remote_hosts, cx));
        // Owners may have to finish something before this window goes away: a
        // checkout that has started writing a repository must not lose the window
        // it belongs to, and the workspace state this reviewer just changed must
        // reach disk. The normal close is the one close an application can
        // intercept, so both are participants in the window's single close guard
        // — asked together, never as a second callback that would replace the
        // first. Each states its own reason in its own region instead of the
        // close happening silently. A third writes down the words still being
        // typed in a composer and never holds the close back.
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
                // Words still being typed in the composer are written down with
                // the draft, so a close has nothing to wait for and nothing to
                // ask.
                Box::new(move |cx: &mut App| {
                    editor_owner
                        .update(cx, |view, cx| {
                            let _ = view.keep_composer_words(cx);
                        })
                        .ok();
                    false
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
            // The reader draws what the host offers and knows, and draws again
            // on every host change, as it did while it observed the host itself.
            this.push_reader_plugin_inputs(cx);
            this.detail.update(cx, |_, cx| cx.notify());
            this.review.group_problem = None;
            this.drop_review_of_unloaded_provider(cx);
            let _ = this.advance_forge_resume(cx);
            this.show_opened_review(cx);
            this.show_forge_file_content(cx);
            this.advance_forge_revisions(cx);
            this.advance_forge_update(cx);
            // Threads the provider answered, or that a reply changed, are the
            // review's now: the reader is handed them in this turn.
            this.sync_discussion(cx);
            this.sync_waiting(cx);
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
                this.refresh_waiting(cx);
                this.local
                    .update(cx, |local, cx| local.count_uncommitted(cx));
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
            review: OpenReview::new(Findings::with_store(None, journal), cx),
            _reply_observer: reply_observer,
            _submit_observer: submit_observer,
            _handoff_observer: handoff_observer,
            _filter_observer: filter_observer,
            _action_observer: action_observer,
            _analyzer_observer: analyzer_observer,
            _detail_subscription: detail_subscription,
            _detail_observer: detail_observer,
            sample: None,
            active: None,
            visit: 0,
            selected: None,
            extensions,
            plugin_slot,
            _extensions_subscription: subscription,
            groups_focus,
            comparison_work_dropped_for: None,
            local,
            picker: None,
            opening_repository: None,
            account: None,
            remote: None,
            sidebar: SidebarState::new(sidebar_focus, cx.focus_handle()),
            waiting: waiting::WaitingState::default(),
            history_scroll: VirtualListScrollHandle::new(),
            history_sizes: RefCell::default(),
            files_scroll: VirtualListScrollHandle::new(),
            name_filter: NameFilter::new(window, cx),
            files_revealed: std::cell::Cell::new(None),
            closed_folders: std::collections::HashSet::new(),
            inspected_ref: None,
            revealed_ref: None,
            holding: Vec::new(),
            pull_answers: HashMap::new(),
            pull_ahead: HashMap::new(),
            range_anchor: None,
            range_diff: None,
            since: review_since::SinceReads::default(),
            row_menu_focus: cx.focus_handle(),
            open_menu: None,
            menu_generation: 0,
            pending_ref_tip: None,
            sidebar_reveal: None,
            reveal_pulse: None,
            pulse_generation: 0,
            pending_head_reveal: false,
            history_notice: None,
            eye_note: None,
            local_description: None,
            uncommitted: None,
            keeping_uncommitted: None,
            local_outcome: None,
            remote_sides: remote_sides::RemoteSides::default(),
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
            restored_active: None,
            pending_state: None,
            state_write: None,
            close_guard: Some(close_guard),
            keep_forge_through_restore: false,
            reviews: ReviewsState::default(),
            revision_ticks: 0,
            _revision_clock: revision_clock,
            _activation: activation,
        };
        // Applied before the first frame, so a saved width can never arrive late
        // and overwrite a layout the reviewer has already chosen here.
        this.resume(state, start.is_none(), cx);
        if let Some(start) = start {
            this.open_location_at(start, open_repository::OpenOrigin::Chosen, window, cx);
        }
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
    /// exactly as it would supersede an interactive open. Without `reopen`,
    /// the saved review and checkout are left closed: a repository named on
    /// the command line takes their place.
    fn resume(&mut self, state: Option<StateStore>, reopen: bool, cx: &mut Context<Self>) {
        let Some(store) = state else {
            return;
        };
        let saved = store.load();
        // Private drafts live beside the workspace state, one file per review.
        let journal = self.review.findings.ledger().journal().clone();
        journal.set_store(Some(crate::publications::beside(&store)));
        self.review.findings =
            Findings::with_store(Some(crate::review_files::drafts(&store)), journal);
        self.review.discussion =
            DiscussionState::with_store(Some(crate::review_files::drafts(&store)));
        self.review.coverage = Coverage::with_store(Some(CoverageStore::beside(&store)));
        self.open_review_records(&store);
        self.state_store = Some(store);
        // An entry whose host and identity disagree is not offered: its path
        // would be opened on the wrong machine.
        let recents: Vec<KnownRepository> = saved
            .recents()
            .iter()
            .filter(|entry| {
                RepositoryLocation::saved(entry.repository(), entry.host(), entry.worktree())
                    .is_some()
            })
            .map(|entry| {
                let known = KnownRepository::new(
                    entry.repository().to_owned(),
                    entry.name().to_owned(),
                    entry.worktree().to_path_buf(),
                );
                match entry.host() {
                    Some(host) => known.on_host(host),
                    None => known,
                }
            })
            .collect();
        let eyes: Vec<(String, proofread_git::HiddenRefs)> = saved
            .recents()
            .iter()
            .map(|entry| {
                (
                    entry.repository().to_owned(),
                    proofread_git::HiddenRefs::from_parts(
                        entry.hidden_refs().iter().cloned(),
                        entry.hidden_prefixes().iter().cloned(),
                    ),
                )
            })
            .collect();
        self.sidebar.closed_folders = saved
            .recents()
            .iter()
            .filter(|entry| !entry.closed_folders().is_empty())
            .map(|entry| {
                (
                    entry.repository().to_owned(),
                    entry.closed_folders().clone(),
                )
            })
            .collect();
        self.local.update(cx, |local, _| {
            local.seed_repositories(recents);
            local.seed_eyes(eyes);
        });
        if let Some(width) = saved.history_width_rem() {
            self.saved_history_width_rem = Some(width);
            self.history_width_rem = width;
        }
        self.sidebar.collapsed = saved.sidebar_collapsed();
        if let Some(width) = saved.sidebar_width_rem() {
            self.sidebar.saved_width_rem = Some(width);
            self.sidebar.width_rem = width;
        }
        self.detail.update(cx, |detail, cx| {
            detail.restore_reading_choices(
                ReadingChoices {
                    single_file: saved.single_file(),
                    split: saved.split(),
                },
                cx,
            )
        });
        if !reopen {
            return;
        }
        self.sidebar.review_open = saved.review().is_some();
        // Where the saved checkout is, read from the saved identity and host
        // together: a path on another host is never opened here.
        let active = saved.active_worktree().and_then(|worktree| {
            RepositoryLocation::saved(
                saved.active_repository().unwrap_or_default(),
                saved.active_host(),
                worktree,
            )
        });
        if let Some(review) = saved.review().cloned() {
            // The review being brought back is what the first frame reads: its
            // draft is handed to the reader here, before any read answers.
            self.begin_resume(review, active.clone(), cx);
        }
        if let Some(location) = active {
            if let (Some(repository), Some(worktree)) =
                (saved.active_repository(), saved.active_worktree())
            {
                let kept = SavedWorktree::new(repository.to_owned(), worktree.to_path_buf());
                let kept = match saved.active_host() {
                    Some(host) => kept.on_host(host),
                    None => kept,
                };
                self.restored_active = Some((location.clone(), kept));
            }
            // Reopening the context the file already records is not a new
            // visit: only a context that differs from the saved one is written.
            self.committed_context = saved
                .active_repository()
                .map(|repository| format!("{repository}|{}", location.path().display()));
            self.local
                .update(cx, |local, cx| local.open_location(location, cx));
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
    fn effective_history_width(&self, window: &Window, floor: Rems) -> Rems {
        let rem = window.rem_size().as_f32();
        let available = window.viewport_size().width.as_f32();
        if rem <= 0. || available <= 0. {
            return rems(self.history_width_rem);
        }
        let min = HISTORY_MIN_WIDTH.0 * rem;
        let sidebar = if self.sidebar_shown() {
            self.effective_sidebar_width(window).as_f32()
        } else {
            0.
        };
        let max = (available - sidebar - floor.0 * rem).max(min);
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

    /// Open the repository that could not be opened again: through the
    /// review being brought back when there is one, so it reopens with it.
    fn retry_repository(&mut self, cx: &mut Context<Self>) {
        self.remote_sides.forget();
        let resuming_pull_request = self.is_resuming_pull_request();
        let open_failed = matches!(
            self.local.read(cx).state(),
            LocalRepositoryState::Failed { .. }
        );
        if retries_the_resume(self.is_resuming(), resuming_pull_request, open_failed) {
            self.retry_resume(cx);
        } else {
            self.local.update(cx, |local, cx| local.retry_open(cx));
        }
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

    /// The checkout to save for the remote `location` while it opens or
    /// cannot be opened: under the repository it was saved or visited as, or,
    /// for one never opened, under its host alone, as a pull request's
    /// checkout is.
    fn unsettled_remote_active(
        &self,
        location: &RepositoryLocation,
        remote: &proofread_remote_client::RemoteLocation,
        local: &LocalGit,
    ) -> SavedWorktree {
        if let Some((_, saved)) = self
            .restored_active
            .as_ref()
            .filter(|(restored, _)| restored == location)
        {
            return saved.clone();
        }
        let alias = remote.alias().to_string();
        let repository = local
            .repositories()
            .iter()
            .find(|entry| entry.host() == Some(alias.as_str()) && entry.path() == remote.path())
            .map_or_else(
                || format!("ssh://{alias}/"),
                |entry| entry.repository().to_owned(),
            );
        SavedWorktree::new(repository, remote.path().to_path_buf()).on_host(alias)
    }

    /// The durable model of this workspace, as the store reads it back.
    fn workspace_state(&self, cx: &App) -> SavedWorkspace {
        let local = self.local.read(cx);
        let recents: Vec<SavedRepository> = local
            .repositories()
            .iter()
            .map(|entry| {
                let saved = SavedRepository::new(
                    entry.repository().to_owned(),
                    entry.name().to_owned(),
                    entry.path().to_path_buf(),
                )
                .with_hidden_refs(local.hidden_in(entry.repository()).names().iter().cloned())
                .with_hidden_prefixes(
                    local
                        .hidden_in(entry.repository())
                        .prefixes()
                        .iter()
                        .cloned(),
                )
                .with_closed_folders(
                    self.sidebar
                        .closed_folders
                        .get(entry.repository())
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                match entry.host() {
                    Some(host) => saved.on_host(host),
                    None => saved,
                }
            })
            .collect();
        let active = match local.summary() {
            Some(summary) => {
                let saved = SavedWorktree::new(
                    summary.id().as_str().to_owned(),
                    summary.path().to_path_buf(),
                );
                Some(match local.host().alias() {
                    Some(alias) => saved.on_host(alias.as_str()),
                    None => saved,
                })
            }
            // A remote checkout stands while it is opened or cannot be, however
            // it was opened: a host that is unreachable today must not lose
            // its review on the next start. A local one that cannot be opened
            // is dropped, as it always was.
            None => match local.unsettled_location() {
                Some(location @ RepositoryLocation::Remote(remote)) => {
                    Some(self.unsettled_remote_active(location, remote, local))
                }
                Some(RepositoryLocation::Local(_)) | None => None,
            },
        };
        SavedWorkspace::new(recents, active, self.saved_history_width_rem)
            .with_sidebar(self.sidebar.saved_width_rem, self.sidebar.collapsed)
            .with_reading(
                self.detail.read(cx).reading_choices().single_file,
                self.detail.read(cx).reading_choices().split,
            )
            .with_review(self.review.committed_review.clone())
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
        // The words in an open editor reach their draft before the source
        // changes: a refusal leaves the review, its editor and its focus as
        // they were and opens nothing. The sample is entered with its own
        // empty review, so its plugin group offer belongs to this visit.
        if self
            .change_source(ActiveSource::Sample, window, cx)
            .is_err()
        {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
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

    /// Switch the workspace back to the repository it has open, the words in an
    /// open editor already kept by the caller.
    fn select_repository_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Local) {
            return;
        }
        self.enter_source(ActiveSource::Local, Some(window), cx);
        self.select_first_local(cx);
    }

    /// Switch the workspace back to the repository it has open, keeping the
    /// words in an open editor first.
    ///
    /// A refusal keeps the source, the review, its editor and its focus as they
    /// were, and no comparison of the repository is selected.
    fn change_to_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Local) {
            return;
        }
        if self.change_source(ActiveSource::Local, window, cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.select_first_local(cx);
    }

    /// Select the first comparison of the repository when nothing is selected.
    fn select_first_local(&mut self, cx: &mut Context<Self>) {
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
    /// shown. The reader's inputs for that review must go with it: a draft,
    /// mark or thread for a review nobody can see would stay on screen, and
    /// nothing repairs that from a frame any more. The words in an open editor
    /// reach their draft first, so taking the editor down cannot lose them; a
    /// write that cannot be made leaves the editor and the reader exactly as
    /// they were. The draft itself is a file on disk and is not touched, so
    /// loading the plugin again and opening the pull request again brings it
    /// back.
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
        // The words belong to the review's draft, not to the screen: they are
        // written down before its editor is taken down. A refusal keeps the
        // editor, its words and the reason, as a navigation does.
        if self.keep_composer_words(cx).is_err() {
            return;
        }
        self.comparison_work_dropped_for = Some(provider);
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        // The review the provider supplied is not this visit's any more. Its
        // editor goes, and the reader is handed what the destination now has —
        // nothing of that draft, marks or threads — in this turn.
        self.review.composer = None;
        self.project_destination(cx);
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
        // The file the reviewer is at, and, in a continuous scroll, the files
        // painted and the one after them. At most a few reads run at once, so
        // scrolling fast through a long review asks for what is near the view
        // and not for every file it passed.
        const READS_AT_ONCE: usize = 3;
        let waiting: Vec<(ComparisonId, FileId)> = {
            let detail = self.detail.read(cx);
            let Some(comparison) = detail.comparison() else {
                return;
            };
            detail
                .files_near_the_view()
                .into_iter()
                .filter(|file| {
                    comparison.file(file).is_some_and(|changed| {
                        [changed.original(), changed.modified()]
                            .into_iter()
                            .any(|side| {
                                side.version()
                                    .and_then(|version| version.content().as_unloaded())
                                    .is_some_and(|unloaded| unloaded.later().is_some())
                            })
                    })
                })
                .map(|file| (comparison.id().clone(), file))
                .collect()
        };
        for (comparison, file) in waiting {
            let room =
                READS_AT_ONCE.saturating_sub(self.extensions.read(cx).forge_files_being_read());
            if room == 0 {
                break;
            }
            self.extensions.update(cx, |host, cx| {
                host.load_forge_file(&comparison, &file, cx);
            });
        }
        // A read starts, or is refused, without a word from the host: the
        // reader says so where the file is drawn.
        self.push_reader_plugin_inputs(cx);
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
        // The words reach the draft before the source changes; a refusal keeps
        // the review on screen, its editor and its focus, and asks for
        // nothing.
        if self
            .change_source(
                ActiveSource::Forge {
                    provider: provider.to_owned(),
                },
                window,
                cx,
            )
            .is_err()
        {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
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
        self.review.leave_source();
        // A ref tip belongs to the repository that was showing; another source
        // must not inherit a reveal or an inspection requested for it.
        self.inspected_ref = None;
        self.revealed_ref = None;
        self.pending_ref_tip = None;
        self.pending_head_reveal = false;
        self.sidebar_reveal = None;
        self.history_notice = None;
        self.eye_note = None;
        // The followed file's history described the source being left, so its
        // rows are no longer destinations in this workspace.
        self.leave_follow_scope();
        // The outline described the previous source. It is suspended until the
        // new source has data, so an old group can never navigate content the
        // workspace no longer shows.
        self.review.observed_groups_for = None;
        self.suspend_groups(cx);
        self.detail.update(cx, |detail, cx| detail.clear(cx));
        // The destination is what the reader holds from here: the review that
        // was left has no draft, mark or thread on this screen any more.
        self.project_destination(cx);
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

    /// Replace the workspace's repository context with `path`.
    ///
    /// The review on screen belongs to the repository being left: its words are
    /// already with its draft, so what it put on screen and in the reader goes
    /// before the context changes. The new repository's own source arrives with
    /// its `RepositoryChanged`.
    fn choose_repository(
        &mut self,
        location: crate::host::RepositoryLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = None;
        self.detach_review_kept(window, cx);
        self.attach_destination(None, cx);
        // A reveal still paging belongs to the repository being left.
        self.pending_head_reveal = false;
        self.pending_ref_tip = None;
        self.sidebar_reveal = None;
        self.revealed_ref = None;
        self.eye_note = None;
        self.local
            .update(cx, |local, cx| local.open_location(location, cx));
    }

    /// Inspect a ref's own history, or return to the default history.
    ///
    /// The ref is never checked out: only the history being read changes, and a
    /// request that cannot start is reported where the comparison belongs. The
    /// chosen ref is also the explicit inspection intent the chrome states, even
    /// when it names the same commit as the checked-out branch.
    fn choose_ref(&mut self, tip: Option<proofread_git::RefTip>, cx: &mut Context<Self>) {
        // Words that cannot be kept keep the review, its editor and the reason
        // on screen; the history being read does not change underneath them.
        if self.drop_branch_review(cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.picker = None;
        self.history_notice = None;
        self.pending_ref_tip = None;
        self.pending_head_reveal = false;
        // A ref scope narrows the commits the workspace holds, so a file scope
        // whose rows may lie outside it is left: the reviewer is returning to
        // the review they were reading, not losing it.
        self.leave_follow_scope();
        let target = tip.as_ref().map(|tip| tip.name().to_owned());
        self.revealed_ref = tip.clone();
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
        if self.drop_branch_review(cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.picker = None;
        self.leave_resume(cx);
        self.inspected_ref = None;
        self.revealed_ref = None;
        self.pending_ref_tip = None;
        self.pending_head_reveal = false;
        self.history_notice = None;
        self.local
            .update(cx, |local, cx| local.switch_worktree(path, name, cx));
    }

    /// React to the local capability: an opened repository, a page, or a commit.
    fn on_local_event(&mut self, event: LocalGitEvent, cx: &mut Context<Self>) {
        self.handle_local_event(event, cx);
        // Whatever changed, the commit on screen is the one the Review menu is
        // for: find out which branches hold it, off the window's thread.
        let shown = self
            .local_description
            .as_ref()
            .map(|description| description.metadata().id().to_owned());
        if let Some(commit) = shown {
            self.prepare_review_menu(&commit, cx);
        }
    }

    fn handle_local_event(&mut self, event: LocalGitEvent, cx: &mut Context<Self>) {
        // An update's own read is applied or failed as one step; it is never
        // the review's own read.
        if self.on_update_read(&event, cx) {
            return;
        }
        match event {
            LocalGitEvent::TipsChecked { base, head, result } => {
                self.on_tips_checked(&base, &head, result, cx);
            }
            // The sidebar, the graph and the header read the counts where they
            // are drawn.
            LocalGitEvent::UncommittedCounted => cx.notify(),
            LocalGitEvent::UncommittedPrepared { request, prepared } => {
                self.on_uncommitted_prepared(&request, prepared, cx);
            }
            LocalGitEvent::RepositoryChanged => {
                if self.local.update(cx, |local, _| local.take_eyes_pruned()) {
                    self.persist_workspace(cx);
                }
                self.note_repository_for_waiting(cx);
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
                    // Leaving a ref scope for the whole graph keeps the reveal
                    // that asked for it: the tip is read for in this graph.
                    let carried = (self.local.read(cx).target().is_none())
                        .then(|| {
                            self.pending_ref_tip
                                .clone()
                                .zip(self.sidebar_reveal.clone())
                        })
                        .flatten();
                    if !holds_forge {
                        self.enter_source(ActiveSource::Local, None, cx);
                        if let Some((tip, marked)) = carried {
                            self.pending_ref_tip = Some(tip);
                            self.sidebar_reveal = Some(marked);
                            self.advance_pending_ref_tip(cx);
                        }
                    }
                }
                self.advance_resume_for_repository(cx);
                if self.active == Some(ActiveSource::Local)
                    && self.selected.is_none()
                    && self.pending_ref_tip.is_none()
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
                if self.pending_head_reveal
                    && let Some(head) = self.head_tip(cx)
                {
                    self.pending_head_reveal = false;
                    self.reveal_from_sidebar(head, cx);
                }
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
                    || self.range_diff.is_some()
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
                // The comparison on screen changed; what coverage knows of it,
                // and the threads that belong to it, are handed over now.
                self.project_destination(cx);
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
                let Some(branch) = self.review.branch.as_mut() else {
                    // Outside a review, the one branch comparison shown is a
                    // range's, under its summary.
                    if self.range_diff.as_ref() == Some(&request) {
                        let shown = review.comparison().clone();
                        self.detail.update(cx, |detail, cx| {
                            detail.show_prepared(&shown, *presentation, cx)
                        });
                        cx.notify();
                    }
                    return;
                };
                // With the scope on, the review's own comparison is read
                // first and kept; the narrower one is shown.
                if branch.awaits_own(&request) {
                    branch.keep_own(*review);
                    self.read_branch(cx);
                    return;
                }
                if branch.shown_request() != request {
                    return;
                }
                let own = branch.request().clone();
                let review = *review;
                let shown = review.comparison().clone();
                branch.ready(review);
                self.detail.update(cx, |detail, cx| {
                    detail.show_prepared(&shown, *presentation, cx)
                });
                // The review is on screen from this completion on: the reader
                // gets its draft and threads here, in the same turn, not from a
                // frame that notices they are missing. While it is still the
                // review being brought back, the record on disk stands.
                self.sync_findings(cx);
                self.sync_discussion(cx);
                self.finish_branch_resume(&own, cx);
                // The marks are learned once the review is no longer the one
                // being resumed, so the record of this review is not stamped
                // with the state of a projection.
                self.sync_coverage(cx);
                self.reveal_after_read(cx);
                self.continue_new_since(cx);
                self.note_review(cx);
                cx.notify();
            }
            LocalGitEvent::BranchPreparationFailed { request, message } => {
                let Some(branch) = self.review.branch.as_mut() else {
                    if self.range_diff.as_ref() == Some(&request) {
                        self.detail
                            .update(cx, |detail, cx| detail.show_problem(message, cx));
                        cx.notify();
                    }
                    return;
                };
                if branch.shown_request() != request && !branch.awaits_own(&request) {
                    return;
                }
                let own = branch.request().clone();
                branch.failed();
                self.fail_branch_resume(&own, &message, cx);
                self.detail
                    .update(cx, |detail, cx| detail.show_problem(message, cx));
                self.project_destination(cx);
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
                if let Some((request, since)) = self
                    .review
                    .branch
                    .as_ref()
                    .map(|branch| (branch.request().clone(), branch.since().cloned()))
                {
                    // A branch comparison is pinned to commits, so a checkout
                    // cannot change what it shows; its read was dropped with the
                    // old context and is simply asked for again.
                    self.start_branch(request, since, cx);
                } else if self.shown_uncommitted().is_some() {
                    // A checkout changes the files these were read from, and
                    // dropped any read of them.
                    self.read_uncommitted(cx);
                } else if let Some(selected) = self.selected.clone() {
                    if still_listed
                        && self.range_diff.take().is_some()
                        && self.range_diff_request(cx).is_some()
                    {
                        // A range is still selected: its diff is read again.
                        self.sync_range_diff(cx);
                    } else if still_listed {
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
                            local.request_commit(&selected, base.clone(), self.visit, cx)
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
                        self.review.leave_group();
                        self.review.group_problem = None;
                        self.review.observed_groups_for = None;
                        self.suspend_groups(cx);
                        self.detail.update(cx, |detail, cx| detail.clear(cx));
                        self.project_destination(cx);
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
    ) -> Option<(ReviewSource, Vec<Comparison>, String)> {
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
        if self.review.observed_groups_for.as_deref() == Some(fingerprint.as_str()) {
            return;
        }
        self.review.observed_groups_for = Some(fingerprint);
        self.extensions.update(cx, |host, cx| {
            host.observe_review(&source, comparisons.iter(), cx)
        });
    }

    /// Suspend the outline until a source supplies a review.
    ///
    /// The empty fingerprint means "already suspended": a host notification
    /// cannot make the workspace suspend the same review twice.
    fn suspend_groups(&mut self, cx: &mut Context<Self>) {
        if self.review.observed_groups_for.as_deref() == Some("") {
            return;
        }
        self.review.observed_groups_for = Some(String::new());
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
        if self.active == Some(ActiveSource::Local) {
            // A commit chosen in the history is a different subject from a
            // branch comparison: the branch review is left, not stacked. Its
            // words are kept first, and a failure keeps the review on screen
            // with the keyboard back in its editor. Nothing this selection
            // would change is changed before the words are safe.
            if self.drop_branch_review(cx).is_err() {
                self.refocus_editor(cx);
                cx.notify();
                return;
            }
        }
        // Choosing a commit in the default history is not inspecting a
        // reference: whatever ref was being inspected no longer describes what
        // is shown, and a reveal queued for it must not override this newer
        // choice. Inside an inspected ref's own scope the explicit intent is
        // still true, so it survives an ordinary ancestor-commit selection.
        if self.local.read(cx).target().is_none() {
            self.inspected_ref = None;
            self.sidebar_reveal = None;
        }
        self.pending_ref_tip = None;
        self.history_notice = None;
        // One row chosen is the selection alone: a range that ended elsewhere
        // is left. Extending a range keeps its anchor across this call.
        self.range_anchor = None;
        if self.active == Some(ActiveSource::Local) {
            if self.select_uncommitted(&id, cx) {
                return;
            }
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
        self.review.leave_group();
        self.detail
            .update(cx, |detail, cx| detail.show(&comparison, cx));
        // What the reader holds is the review now shown, not the one selected
        // before this turn: its marks, threads and draft follow the comparison.
        self.project_destination(cx);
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
        self.review.branch_target = None;
        self.open_picker(PickerKind::BranchTarget, window, cx);
    }

    /// Remember the target and ask for the feature.
    fn choose_branch_target(&mut self, tip: RefTip, window: &mut Window, cx: &mut Context<Self>) {
        self.review.branch_target = Some(tip);
        self.open_picker(PickerKind::BranchFeature, window, cx);
    }

    /// Pin both chosen refs and show what the feature proposes since the merge
    /// base, which is where every branch review starts.
    fn choose_branch_feature(
        &mut self,
        feature: RefTip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = None;
        let Some(target) = self.review.branch_target.clone() else {
            return;
        };
        let request = Self::branch_request(&target, &feature);
        // The words reach the draft before the pins, the selection and the
        // persisted review change; a refusal keeps the review on screen, its
        // editor and its focus, and the target the reviewer chose.
        match self.change_to_branch(request, None, window, cx) {
            Ok(true) => self.review.branch_target = None,
            Ok(false) => {}
            Err(_) => {
                self.refocus_editor(cx);
                cx.notify();
            }
        }
    }

    /// The request two chosen refs make: both pinned to the commits they named,
    /// compared at their merge base, which is where a branch review starts.
    fn branch_request(target: &RefTip, feature: &RefTip) -> BranchRequest {
        let pin = |tip: &RefTip| PinnedRevision::new(tip.display(), tip.oid());
        BranchRequest::new(pin(target), pin(feature), BranchComparisonMode::MergeBase)
    }

    /// Show one branch comparison.
    ///
    /// The request is already pinned, so it is the whole identity of what is
    /// shown: asking again for the comparison on screen, or on its way, changes
    /// nothing, and a failed one is read again.
    fn show_branch(&mut self, request: BranchRequest, cx: &mut Context<Self>) {
        self.show_branch_since(request, None, cx);
    }

    /// Show one branch review, offering, or narrowed to, what is new since the
    /// reviewer last read it.
    pub(crate) fn show_branch_since(
        &mut self,
        request: BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        cx: &mut Context<Self>,
    ) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        if self.review.branch.as_ref().is_some_and(|branch| {
            branch.request() == &request && branch.since() == since.as_ref() && branch.is_current()
        }) {
            return;
        }
        if self.review.branch.is_none() {
            self.review.before_branch = self.selected.clone();
        }
        self.leave_follow_scope();
        self.pending_ref_tip = None;
        self.history_notice = None;
        self.local_description = None;
        self.local_outcome = None;
        self.local.update(cx, |local, _| local.cancel_commit());
        self.start_branch(request, since, cx);
    }

    /// Read the branch comparison again, whatever was on screen.
    fn start_branch(
        &mut self,
        request: BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        cx: &mut Context<Self>,
    ) {
        // A read of the review itself supersedes an update still being read.
        self.cancel_update();
        let mut review = BranchReview::preparing(request, since);
        // The review's own comparison, already read, stays when only the scope
        // changes.
        if let Some(own) = self
            .review
            .branch
            .as_ref()
            .filter(|branch| branch.request() == review.request())
            .and_then(|branch| branch.own_comparison())
        {
            review.keep_own(own.clone());
        }
        let id = review.shown_request().comparison_id();
        self.selected = Some(id.clone());
        self.range_diff = None;
        self.review.leave_group();
        self.review.branch = Some(review);
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&id, cx));
        // The review being read replaces what the reader held; its draft,
        // marks and threads follow it from the start.
        self.project_destination(cx);
        self.read_branch(cx);
        self.note_review(cx);
        cx.notify();
    }

    /// Ask for the branch review's next read: its own comparison, or, once
    /// that is kept, the scope's.
    pub(crate) fn read_branch(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.review.branch.as_ref().map(BranchReview::next_read) else {
            return;
        };
        let started = self.local.update(cx, |local, cx| {
            local.request_branch(request, self.visit, cx)
        });
        if let Err(problem) = started {
            // The detail was just told this comparison is being prepared, so a
            // request that could not start is answered here.
            if let Some(branch) = self.review.branch.as_mut() {
                branch.failed();
            }
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
    }

    /// Compare the same two pinned revisions in another mode.
    pub(crate) fn set_branch_mode(&mut self, mode: BranchComparisonMode, cx: &mut Context<Self>) {
        let Some(branch) = self.review.branch.as_ref() else {
            return;
        };
        let request = branch.request().in_mode(mode);
        // A mode is a way to read the whole review: the scope stays offered.
        let since = branch
            .since()
            .cloned()
            .map(|since| proofread_workspace_store::SavedSince {
                shown: false,
                ..since
            });
        self.show_branch_since(request, since, cx);
    }

    /// Show the whole review, or only what is new since the last read.
    pub(crate) fn set_review_scope(&mut self, new_only: bool, cx: &mut Context<Self>) {
        let Some(branch) = self.review.branch.as_ref() else {
            return;
        };
        let Some(since) = branch.since() else {
            return;
        };
        if since.shown == new_only {
            return;
        }
        let since = proofread_workspace_store::SavedSince {
            shown: new_only,
            ..since.clone()
        };
        let request = branch.request().clone();
        self.show_branch_since(request, Some(since), cx);
    }

    /// Switch between the merge-base and the tip-to-tip comparison.
    fn toggle_branch_mode(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.review.branch.as_ref() else {
            return;
        };
        let mode = match branch.request().mode() {
            BranchComparisonMode::MergeBase => BranchComparisonMode::TipToTip,
            BranchComparisonMode::TipToTip => BranchComparisonMode::MergeBase,
        };
        self.set_branch_mode(mode, cx);
    }

    /// Show or hide what stands behind the review on screen: its description
    /// and commits, in the list column, or, where the column has no tabs, in the
    /// band of a pull request.
    pub(crate) fn toggle_review_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.narrow_review(window, cx) {
            // The column is not beside the diff: the view is a list over it.
            if self.review.narrow_list && self.review.column.tab == ColumnTab::Commits {
                self.close_narrow_list(window, cx);
            } else {
                self.show_list(ColumnTab::Commits, window, cx);
            }
            return;
        }
        if self.files_navigator(cx) {
            let next = if self.review.column.tab == ColumnTab::Commits {
                ColumnTab::Files
            } else {
                ColumnTab::Commits
            };
            self.set_column_tab(next, cx);
            return;
        }
        self.review.description_open = !self.review.description_open;
        if self.review.description_open && matches!(self.active, Some(ActiveSource::Forge { .. })) {
            // The commits are read the first time they are wanted, and a
            // provider that does not list them is never asked.
            self.extensions
                .update(cx, |host, cx| host.show_forge_commits(cx));
        }
        cx.notify();
    }

    /// Open one commit of the feature on its own, which leaves the aggregate
    /// review: the commit is a different subject, read from its own parent.
    pub(crate) fn open_branch_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        self.select_comparison(commit_comparison_id(oid), cx);
    }

    /// Leave the branch review for the commit the reviewer came from, once its
    /// words are with the draft.
    ///
    /// This is the title's way back into the history: leaving is one step and
    /// arriving at the commit that was selected before the review began is
    /// one selection. Words that cannot be kept leave the review, its editor
    /// and the reason on screen.
    pub(super) fn close_branch_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), composer::WordsNotKept> {
        if self.review.branch.is_none() {
            return Ok(());
        }
        // The selected commit belongs to the review being left; the
        // attachment below resets the review state.
        let before = self.review.before_branch.clone();
        self.detach_review(window, cx)?;
        self.end_branch_review(cx);
        self.show_before_branch(before, cx);
        cx.notify();
        Ok(())
    }

    /// Stop showing a branch review and clear what it put on screen.
    ///
    /// Leaving is the same fallible step wherever the reviewer goes: the words
    /// in an open editor are kept with the review first, and when they cannot
    /// be, nothing else changes and the caller must not go on.
    ///
    /// Returns whether there was a branch review to leave. The caller decides
    /// what is shown next: the history navigations that call this select a
    /// comparison of their own.
    fn drop_branch_review(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<bool, composer::WordsNotKept> {
        if self.review.branch.is_none() {
            return Ok(false);
        }
        self.detach_review_here(cx)?;
        self.end_branch_review(cx);
        Ok(true)
    }

    /// Forget the branch comparison once its words are with the draft: what it
    /// pinned, what the window said about it and the read in flight.
    ///
    /// The historical selection and the notes that belong to the window stay;
    /// attachment is the caller's next step, and the comparison it shows is the
    /// one it chose.
    fn end_branch_review(&mut self, cx: &mut Context<Self>) {
        self.review.branch = None;
        self.review.pending_update = None;
        self.review.revisions.clear();
        self.local.update(cx, |local, _| local.cancel_branch());
        self.selected = None;
        self.review.leave_group();
        self.note_review(cx);
    }

    /// Return to the commit that was selected when the review began, or to the
    /// first comparison of the history when that commit is no longer in it.
    fn show_before_branch(&mut self, before: Option<ComparisonId>, cx: &mut Context<Self>) {
        let order = self.comparison_order(cx);
        let target = before
            .filter(|id| order.contains(id) || self.local.read(cx).dirty_checkout(id).is_some())
            .or_else(|| order.into_iter().next());
        if let Some(id) = target {
            self.select_comparison(id, cx);
        }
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
        self.range_diff = None;
        self.review.leave_group();
        self.local_description = None;
        self.local_outcome = None;
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&commit, cx));
        let started = self.local.update(cx, |local, cx| {
            local.request_commit(&commit, base.clone(), self.visit, cx)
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
        // The comparison being read, or its failure, replaces what the reader
        // held: marks and threads move with it now.
        self.project_destination(cx);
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
            || self.review.branch.is_some()
            || self.shown_uncommitted().is_some()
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
        let host = self.local.read(cx).host().clone();
        self.follow_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    host.read_file_history(&repository, &file, FILE_HISTORY_LIMIT)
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
        self.follow_order().unwrap_or_else(|| {
            if self.active == Some(ActiveSource::Local) {
                self.local.read(cx).row_order()
            } else {
                self.comparison_order(cx)
            }
        })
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
        if self.active != Some(ActiveSource::Local) || self.review.branch.is_some() {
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
            local.request_commit(&commit, base.clone(), self.visit, cx)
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
        if self.active != Some(ActiveSource::Local) || self.review.branch.is_some() {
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
        let selected = self.review.selected_group.as_ref()?;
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
                self.review.group_problem = Some(problem);
                cx.notify();
                return false;
            }
        };
        self.review.group_problem = None;
        self.select_comparison(resolved.comparison, cx);
        // The group stays selected while its destination changes: the outline
        // names the meaning being reviewed, and the strip names the exact
        // comparison and file.
        self.review.selected_group = Some(group.id().clone());
        self.review.group_member = index;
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
            self.review.group_problem =
                Some("This group is no longer part of the loaded plugin's outline.".to_owned());
            cx.notify();
            return;
        };
        if group.member_count() == 0 {
            self.review.group_problem = Some(format!(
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
        let target =
            (self.review.group_member as isize + delta).clamp(0, count as isize - 1) as usize;
        if target == self.review.group_member {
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
        let position = self.review.group_member.min(count - 1);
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
            .review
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
            .row_order()
            .iter()
            .position(|row| row == selected);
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
        self.sidebar_reveal = None;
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
        let hidden = self.local.read(cx).hidden_refs();
        for tip in self.local.read(cx).ref_tips() {
            if scoped && !loaded.iter().any(|oid| oid == tip.oid()) {
                continue;
            }
            // A hidden ref is not a stop: its tip may not be in the graph.
            if !scoped && hidden.contains(tip.name()) {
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

    /// Pulse the commit row a sidebar reveal landed on for a moment, then drop
    /// the pulse. A newer reveal replaces it; the old timer then does nothing.
    fn pulse_revealed_row(&mut self, oid: &str, cx: &mut Context<Self>) {
        self.pulse_generation += 1;
        let generation = self.pulse_generation;
        self.reveal_pulse = Some(commit_comparison_id(oid));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(history::PULSE).await;
            this.update(cx, |this, cx| {
                if this.pulse_generation == generation {
                    this.reveal_pulse = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Select one reference's tip, reading further pages if its row is not read.
    fn inspect_ref_tip(&mut self, tip: RefTip, cx: &mut Context<Self>) {
        // The newest reveal wins over a worktree click still waiting for refs.
        self.pending_head_reveal = false;
        let loaded = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .any(|entry| entry.oid() == tip.oid());
        if loaded {
            self.pending_ref_tip = None;
            self.history_notice = None;
            let marked = self.sidebar_reveal.as_deref() == Some(tip.name());
            let inspected = (tip.kind() != RefKind::Head
                && (marked || !self.is_checked_out(&tip, cx)))
            .then(|| tip.clone());
            self.select_comparison(commit_comparison_id(tip.oid()), cx);
            // The selection above is an ordinary one and clears the intent, so
            // the requested ref is recorded after it.
            self.revealed_ref = inspected.clone();
            self.inspected_ref = inspected;
            self.reveal_selected_row(cx);
            if marked {
                self.pulse_revealed_row(tip.oid(), cx);
            }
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
        // The reveal waits on the whole graph. If the read that should have
        // left the scope failed and the scope came back, it is not paged on.
        if self.local.read(cx).target().is_some() {
            self.pending_ref_tip = None;
            return;
        }
        let marked = self.sidebar_reveal.as_deref() == Some(tip.name());
        let inspected = (tip.kind() != RefKind::Head && (marked || !self.is_checked_out(&tip, cx)))
            .then(|| tip.clone());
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
            self.revealed_ref = inspected.clone();
            self.inspected_ref = inspected;
            self.reveal_selected_row(cx);
            if marked {
                self.pulse_revealed_row(tip.oid(), cx);
            }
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

    /// The ref last revealed, while the repository stays open.
    fn revealed_ref(&self) -> Option<&RefTip> {
        self.revealed_ref.as_ref()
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
            Some(ActiveSource::Local) if self.review.branch.is_some() => {
                Some(SelectedEntry::Branch)
            }
            Some(ActiveSource::Local) if self.shown_uncommitted().is_some() => {
                Some(SelectedEntry::Uncommitted)
            }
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

    /// The repository's place in the title bar: its name goes back to the
    /// repository, and its chevron chooses another repository.
    ///
    /// What the history shows is chosen in the sidebar, so the title bar keeps
    /// only the repository's name.
    fn render_local_context(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let repository = {
            let local = self.local.read(cx);
            let Some(summary) = local.summary() else {
                let (name, switchable) = match local.state() {
                    LocalRepositoryState::Opening { path } => {
                        (format!("Opening {}…", display_name(path)), false)
                    }
                    LocalRepositoryState::Failed { path, .. } => (display_name(path), true),
                    _ => (NO_REPOSITORY.to_owned(), true),
                };
                // With no repository open, the chevron still reaches the
                // repositories visited.
                let switchable = switchable && !local.repositories().is_empty();
                let status = div()
                    .id("proofread-context")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(name.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(name);
                let chevron = switchable.then(|| self.repository_switch_button(cx));
                return gpui_kit::base::h_flex()
                    .gap_1()
                    .items_center()
                    .child(status)
                    .children(chevron)
                    .into_any_element();
            };
            summary.repository_name()
        };
        let reviewing = self.reviewing(cx);
        let name = Button::new("proofread-titlebar-repository")
            .ghost()
            .icon(IconName::Folder)
            // Never squeezed out of the band: long names truncate, the
            // control keeps a usable width.
            .min_w(rems(2.))
            .max_w(rems(12.))
            .label(repository.clone())
            .accessibility_label(repository)
            .selected(!reviewing)
            .when(reviewing, |this| this.tooltip("Back to the repository"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.back_to_repository(window, cx);
            }));
        let chevron = self.repository_switch_button(cx);
        place_control(
            "proofread-repository-place",
            "Repository",
            name,
            chevron,
            3.,
            cx,
        )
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
            kind,
            command: command.clone(),
            reason,
            problem: None,
            nearby: None,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let view = this.clone();
            let rem = window.rem_size();
            this.update(cx, |this, cx| {
                this.render_picker_dialog(view, dialog, kind, rem, cx)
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
            PickerKind::PullRequest => self.waiting_rows(cx),
            PickerKind::Reviews => self.review_rows(cx),
            PickerKind::Repository => self.repository_rows(cx),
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
                            group: None,
                            badge: None,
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
                    group: None,
                    badge: None,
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
                    group: None,
                    badge: None,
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
            .review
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
                group: None,
                badge: None,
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
                    group: None,
                    badge: None,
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
            PickerChoice::BranchFeature(tip) => self.choose_branch_feature(tip, window, cx),
            PickerChoice::Repository(location) => {
                self.open_location_at(location, open_repository::OpenOrigin::Chosen, window, cx)
            }
            PickerChoice::Browse => self.browse_for_repository(window, cx),
            PickerChoice::Remote => self.open_remote_form(window, cx),
            PickerChoice::Nearby { path, .. } => {
                self.open_repository_at(path, open_repository::OpenOrigin::Chosen, window, cx)
            }
            PickerChoice::Worktree { path, name } => self.choose_worktree(path, name, cx),
            PickerChoice::Ref(tip) => self.choose_ref(tip, cx),
            PickerChoice::Checkout(tip) => self.choose_checkout(tip, cx),
            PickerChoice::File { id, .. } => self.choose_file(&id, window, cx),
            PickerChoice::Filter(key) => self.choose_file_filter(key, cx),
            PickerChoice::Command(command) => self.run_command_choice(command.target, window, cx),
            PickerChoice::Review(key) => self.switch_review(&key, window, cx),
            PickerChoice::WaitingPullRequest(address) => {
                self.submit_pull_request(address, window, cx);
            }
            PickerChoice::ReviewBranch(tip) => self.review_branch(tip, window, cx),
            PickerChoice::Run(id) => self.run_command(id, window, cx),
            PickerChoice::ConnectAccount(provider) => {
                self.connect_account_for_waiting(provider, window, cx)
            }
            PickerChoice::FindingAction { finding, key } => {
                self.run_finding_action(&finding, &key, cx)
            }
        }
    }

    /// The palette's rows: every command by its task name, with its key, and
    /// the reason it cannot run now when it cannot.
    fn command_rows(&self, cx: &App) -> Vec<PickerRow> {
        self.command_choices(cx)
            .into_iter()
            .map(|(name, choice)| {
                let id = match &choice.target {
                    commands::CommandTarget::Registered(id) => format!("proofread-command/{id}"),
                    commands::CommandTarget::Source(SourceKind::Repository) => {
                        "proofread-command/source/repository".to_owned()
                    }
                    commands::CommandTarget::Source(SourceKind::Sample) => {
                        "proofread-command/source/sample".to_owned()
                    }
                    commands::CommandTarget::Source(SourceKind::Forge(provider)) => {
                        format!("proofread-command/source/{provider}")
                    }
                    commands::CommandTarget::ConnectAccount(provider) => {
                        format!("proofread-command/connect-account/{provider}")
                    }
                    commands::CommandTarget::ComparisonTool(selection) => format!(
                        "proofread-command/show-as/{}",
                        selection.contribution().unwrap_or("text")
                    ),
                };
                PickerRow {
                    id,
                    label: name,
                    selected: choice.current,
                    hint: choice.unavailable.clone(),
                    group: None,
                    badge: None,
                    choice: PickerChoice::Command(choice),
                }
            })
            .collect()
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
    ///
    /// The surface follows the palettes of the editors reviewers come from: one
    /// frame anchored near the top, the picker's name above a large search
    /// field, rows that mark the typed text, and a footer that names the keys
    /// and carries any word about the list. Escape or a click outside closes it.
    fn render_picker_dialog(
        &self,
        this: Entity<Proofread>,
        dialog: Dialog,
        kind: PickerKind,
        rem: Pixels,
        cx: &mut App,
    ) -> Dialog {
        let Some(picker) = &self.picker else {
            return dialog;
        };
        let command = picker.command.clone();
        let owner = command.entity_id();
        let context = self.local.read(cx).context_key();
        let rows = Rc::new(self.picker_rows(kind, cx));
        // Move is offered while a row is listed to move through.
        let has_rows = command.read(cx).matched_count() > 0;
        // The rows are built again whenever the query changes (`on_query`
        // refreshes the window), so each marks the text typed so far.
        let query = command.read(cx).query(cx).trim().to_owned();
        let match_colour = cx.theme().foreground;
        let items = rows
            .iter()
            .map(|row| {
                let label = row.label.clone();
                let id = row.id.clone();
                let active = row.selected;
                let hint = row.hint.clone();
                let badge = row.badge.clone();
                let (key, unavailable) = match &row.choice {
                    PickerChoice::Command(choice) => {
                        (choice.key.clone(), choice.unavailable.is_some())
                    }
                    _ => (None, false),
                };
                let key_text = match &row.choice {
                    PickerChoice::Command(choice) => choice.key_text(),
                    _ => None,
                };
                let keywords = match &row.choice {
                    PickerChoice::Repository(location) => location.display(),
                    PickerChoice::Worktree { path, .. } => path.display().to_string(),
                    PickerChoice::Nearby { path, typed } => {
                        format!("{} {typed}", path.display())
                    }
                    PickerChoice::Ref(Some(tip)) => format!("{} {}", tip.name(), tip.short_oid()),
                    PickerChoice::Ref(None) => "HEAD".to_owned(),
                    PickerChoice::Checkout(tip)
                    | PickerChoice::BranchTarget(tip)
                    | PickerChoice::BranchFeature(tip)
                    | PickerChoice::ReviewBranch(tip) => {
                        format!("{} {}", tip.name(), tip.short_oid())
                    }
                    PickerChoice::File { search, .. } => search.clone(),
                    PickerChoice::WaitingPullRequest(address) => format!("{label} {address}"),
                    PickerChoice::Filter(_)
                    | PickerChoice::Browse
                    | PickerChoice::Remote
                    | PickerChoice::Command(_)
                    | PickerChoice::Review(_)
                    | PickerChoice::Run(_)
                    | PickerChoice::ConnectAccount(_)
                    | PickerChoice::FindingAction { .. } => label.clone(),
                };
                let query = query.clone();
                CommandItem::new()
                    .label(label.clone())
                    .keywords([keywords])
                    .checked(active)
                    .disabled(unavailable)
                    .child(move |_, cx| {
                        // A command says its key, or why it cannot run now, in
                        // its name, so neither is only a picture; a row's
                        // state word is in its name too.
                        let named = match &badge {
                            Some(badge) => format!("{label} · {}", badge.words),
                            None => label.clone(),
                        };
                        let accessible = match (&hint, &key_text) {
                            (Some(hint), _) if unavailable => {
                                format!("{named} · Unavailable: {hint}")
                            }
                            (Some(hint), _) => format!("{named} · {hint}"),
                            (None, Some(key)) => format!("{named} · {key}"),
                            (None, None) => named,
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
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_base()
                            // The current destination wears the list's check
                            // at the row's end, so the accent stays for the
                            // typed text.
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(highlight_query(
                                        &label,
                                        &query,
                                        match_colour,
                                    )))
                                    .when_some(hint.clone(), |this, hint| {
                                        this.child(
                                            div()
                                                .truncate()
                                                .text_size(proofread_theme::SMALL)
                                                .text_color(cx.theme().muted_foreground)
                                                .child(hint),
                                        )
                                    }),
                            )
                            .when_some(badge.clone(), |this, badge| {
                                this.child(render_badge(badge, cx))
                            })
                            .when_some(key.clone(), |this, key| {
                                this.child(div().flex_shrink_0().child(Kbd::new(key)))
                            })
                    })
            })
            .collect::<Vec<_>>();
        // Rows that name a heading are listed under it, in the order the
        // headings first appear; the Kit reports a choice as its heading's
        // index and its place under it, which `sections` turns back into the
        // row it was.
        let mut sections: Vec<(Option<&'static str>, Vec<usize>)> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            match sections.iter_mut().find(|(group, _)| *group == row.group) {
                Some((_, members)) => members.push(index),
                None => sections.push((row.group, vec![index])),
            }
        }
        let grouped = rows.iter().any(|row| row.group.is_some());
        let row_of: Rc<dyn Fn(usize, usize) -> usize> = {
            let sections: Vec<Vec<usize>> = sections
                .iter()
                .map(|(_, members)| members.clone())
                .collect();
            Rc::new(move |section, row| {
                sections
                    .get(section)
                    .and_then(|members| members.get(row))
                    .copied()
                    .unwrap_or(row)
            })
        };
        let mut items: Vec<Option<CommandItem>> = items.into_iter().map(Some).collect();
        let groups: Vec<CommandGroup> = if grouped {
            sections
                .iter()
                .map(|(heading, members)| {
                    let group = CommandGroup::new()
                        .items(members.iter().filter_map(|index| items[*index].take()));
                    match heading {
                        Some(heading) => group.label(*heading),
                        None => group,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let items: Vec<CommandItem> = items.into_iter().flatten().collect();
        let empty_message = match kind {
            PickerKind::File => "No changed file matches.".to_owned(),
            PickerKind::Filter => "No file filter matches.".to_owned(),
            PickerKind::Commands => "No command matches.".to_owned(),
            PickerKind::FindingAction => "No finding action matches.".to_owned(),
            PickerKind::Reviews => "No review, pull request or branch matches.".to_owned(),
            PickerKind::Repository => {
                "No visited repository matches. Enter opens the path as typed.".to_owned()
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
        // One way to choose a row, for the pointer (through the Kit's own
        // confirmation) and for Enter (taken below, so it acts in the keypress
        // and not a turn later).
        let choose: ChooseRow = {
            let view = this.clone();
            Rc::new(move |row_ix, window, cx| {
                let Some(row) = rows.get(row_ix) else {
                    return;
                };
                let choice = row.choice.clone();
                view.update(cx, |view, cx| {
                    if view
                        .picker
                        .as_ref()
                        .is_none_or(|picker| picker.command.entity_id() != owner)
                        || view.local.read(cx).context_key() != context
                    {
                        return;
                    }
                    // The picker is finished with before the dialog's exit
                    // transition is: what the choice opens next may be a picker.
                    view.picker = None;
                    window.close_dialog(cx);
                    view.choose_picker_row(choice, window, cx);
                });
            })
        };
        let mut content = div()
            .id("proofread-picker")
            .test_support()
            .capture_action({
                let choose = choose.clone();
                let row_of = row_of.clone();
                let highlighted = command.clone();
                move |_: &gpui_kit::base::actions::Confirm, window, cx| {
                    match highlighted.read(cx).selected_index() {
                        Some(index) => choose(row_of(index.section, index.row), window, cx),
                        // Nothing is highlighted: the picker's own typed-text
                        // rule, if it has one, decides.
                        None => cx.propagate(),
                    }
                }
            })
            .flex()
            .flex_col()
            .min_w_0()
            // The picker's name, quiet above the search field it names (the
            // field carries it as its accessible name).
            .child(
                div()
                    .id("proofread-picker-title")
                    .px_3()
                    .pt_2p5()
                    .text_size(proofread_theme::SMALL)
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(kind.title()),
            )
            .child(
                groups
                    .into_iter()
                    .fold(Command::new(&command).items(items), Command::group)
                    .bordered(false)
                    .large()
                    .placeholder(kind.placeholder())
                    .aria_label(kind.title())
                    .max_h(rems(26.))
                    .empty(move |state, _, cx| {
                        let message = if kind == PickerKind::PullRequest {
                            if state.query(cx).trim().is_empty() {
                                "Paste the link to a pull request. No local clone is needed."
                                    .to_owned()
                            } else {
                                "Press Enter to review this pull request.".to_owned()
                            }
                        } else {
                            empty_message.clone()
                        };
                        div()
                            .id("proofread-picker-empty")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(message.clone())
                            .px_2()
                            .py_6()
                            .text_center()
                            .text_base()
                            .text_color(cx.theme().muted_foreground)
                            .child(message)
                    })
                    .on_query({
                        let view = this.clone();
                        move |_, window, cx| {
                            // The rows mark the typed text, so they are built
                            // again for each change to it.
                            window.refresh();
                            // Editing the address or the path clears the
                            // stale reason.
                            if kind != PickerKind::PullRequest && kind != PickerKind::Repository {
                                return;
                            }
                            view.update(cx, |view, cx| {
                                if let Some(picker) = &mut view.picker
                                    && (picker.problem.take().is_some()
                                        | picker.nearby.take().is_some())
                                {
                                    window.refresh();
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .on_confirm({
                        let choose = choose.clone();
                        let row_of = row_of.clone();
                        move |index, window, cx| {
                            choose(row_of(index.section, index.row), window, cx)
                        }
                    }),
            );
        // Words about the list (why it opened, what could not be read, what a
        // typed address lacks) stand at the footer's leading edge, under the
        // rows they are about.
        let note = |id: &'static str, role: Role, words: String, colour| {
            div()
                .id(id)
                .role(role)
                .test_support()
                .aria_label(words.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(colour)
                .child(words)
                .into_any_element()
        };
        let muted = cx.theme().muted_foreground;
        let mut notes: Vec<AnyElement> = Vec::new();
        if kind == PickerKind::Repository {
            if let Some(reason) = self.picker.as_ref().and_then(|picker| picker.reason) {
                notes.push(note(
                    "proofread-compare-needs-repository",
                    Role::Status,
                    reason.to_owned(),
                    cx.theme().foreground,
                ));
            }
            // A folder that could not be opened is answered here, under the
            // path, so the next try starts from what was typed.
            if let Some(problem) = self
                .picker
                .as_ref()
                .and_then(|picker| picker.problem.clone())
            {
                notes.push(note(
                    "proofread-repository-problem",
                    Role::Alert,
                    problem,
                    cx.theme().danger,
                ));
            }
            // Enter reads the path as typed when no visited repository matches
            // it, so typing a path and pressing Enter does what the Open
            // button beside it does; the placeholder and the footer say so.
            let typed = command.clone();
            let opener = this.clone();
            content =
                content.capture_action(move |_: &gpui_kit::base::actions::Confirm, window, cx| {
                    let (matched, path) = {
                        let state = typed.read(cx);
                        (state.matched_count(), state.query(cx).trim().to_owned())
                    };
                    if matched > 0 || path.is_empty() {
                        cx.propagate();
                        return;
                    }
                    opener.update(cx, |view, cx| view.open_typed_repository(path, window, cx));
                });
        } else if kind == PickerKind::PullRequest {
            if let Some(problem) = self
                .picker
                .as_ref()
                .and_then(|picker| picker.problem.clone())
            {
                notes.push(note(
                    "proofread-pull-request-problem",
                    Role::Alert,
                    problem,
                    cx.theme().danger,
                ));
            }
            // Enter reads the address as typed: there is no row to choose, so
            // typing a link and pressing Enter does what Open does.
            let typed = command.clone();
            let opener = this.clone();
            content =
                content.capture_action(move |_: &gpui_kit::base::actions::Confirm, window, cx| {
                    let (matched, address) = {
                        let state = typed.read(cx);
                        (state.matched_count(), state.query(cx).trim().to_owned())
                    };
                    if matched > 0 || address.is_empty() {
                        cx.propagate();
                        return;
                    }
                    opener.update(cx, |view, cx| view.submit_pull_request(address, window, cx));
                });
        } else if let Some(problem) = self.local.read(cx).catalog_problem() {
            // A checkout the catalog could not attribute to this repository,
            // or a main checkout it cannot identify, is stated here rather than
            // silently missing from the list.
            notes.push(note(
                "proofread-picker-catalog-problem",
                Role::Status,
                problem.to_owned(),
                muted,
            ));
        }
        if kind == PickerKind::File
            && let Some(line) = self.file_filter_picker_line(cx)
        {
            notes.push(note(
                "proofread-picker-filter-summary",
                Role::Status,
                line,
                muted,
            ));
        }
        let mut actions = gpui_kit::base::h_flex().flex_shrink_0().gap_2();
        if kind == PickerKind::Repository {
            let this = this.clone();
            let command = command.clone();
            actions = actions.child(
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
                            view.open_typed_repository(path, window, cx);
                        });
                    }),
            );
        }
        if kind == PickerKind::PullRequest {
            let this = this.clone();
            let typed = command.clone();
            actions = actions.child(
                Button::new("proofread-pull-request-open")
                    .small()
                    .outline()
                    .label("Review")
                    .on_click(move |_, window, cx| {
                        let address = typed.read(cx).query(cx).trim().to_owned();
                        if address.is_empty() {
                            return;
                        }
                        this.update(cx, |view, cx| view.submit_pull_request(address, window, cx));
                    }),
            );
        }
        // The keys are read from the keymap, as every key the interface
        // shows; a key that is not bound is not offered.
        let hint = |keys: AnyElement, words: &'static str| {
            gpui_kit::base::h_flex()
                .gap_1()
                .items_center()
                .child(keys)
                .child(words)
        };
        let cap = |action: &dyn gpui_kit::Action| proofread_keys::key_cap(action, cx);
        let moves = cap(&gpui_kit::base::actions::SelectUp)
            .zip(cap(&gpui_kit::base::actions::SelectDown))
            .filter(|_| has_rows)
            .map(|(up, down)| {
                gpui_kit::base::h_flex()
                    .gap_0p5()
                    .child(up)
                    .child(down)
                    .into_any_element()
            });
        let enter = cap(&gpui_kit::base::actions::Confirm { secondary: false });
        // Escape first empties a search that has text, then closes.
        let escape_verb = if query.is_empty() { "Close" } else { "Clear" };
        let escape = cap(&gpui_kit::base::actions::Cancel);
        let hints = gpui_kit::base::h_flex()
            .id("proofread-picker-keys")
            .test_support()
            .flex_shrink_0()
            .gap_3()
            .items_center()
            .text_size(proofread_theme::SMALL)
            .text_color(muted)
            .when_some(moves, |this, keys| this.child(hint(keys, "Move")))
            .when_some(enter, |this, key| {
                this.child(hint(key.into_any_element(), kind.confirm_verb()))
            })
            .when_some(escape, |this, key| {
                this.child(hint(key.into_any_element(), escape_verb))
            });
        let footer = gpui_kit::base::h_flex()
            .id("proofread-picker-footer")
            .test_support()
            .w_full()
            .gap_3()
            .items_center()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                gpui_kit::base::v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .children(notes),
            )
            .child(hints)
            .child(actions);
        dialog
            // One frame as wide as a palette, filled edge to edge by the
            // picker, edged by the dialog's own hairline as every popover is:
            // it holds the keyboard while open, and its caret and highlighted
            // row show where, so it needs no frame in the accent.
            .w(rem * 46.)
            .bg(cx.theme().popover)
            .p_0()
            // Escape or a click outside closes it, as every editor's palette.
            .close_button(false)
            // A picker is in and out at once: a palette that fades out would
            // still sit over the window, and take the keys, for a moment after
            // the command it ran had moved on.
            .entrance(DialogEntrance::None)
            .child(content.child(footer))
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
        let is_local = self.active == Some(ActiveSource::Local);
        // A folder being read before it opens takes the repository's place,
        // whatever the window still shows below.
        let opening = self.opening_repository_label();
        let local_context = match &opening {
            Some(label) => Some(
                div()
                    .id("proofread-context")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(label.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(label.clone())
                    .into_any_element(),
            ),
            None => is_local.then(|| self.render_local_context(cx)),
        };
        // A local repository's chooser REPLACES the wordmark: the window title
        // still names the application, and the band's space belongs to the
        // repository, checkout and actual branch. Other sources keep the
        // wordmark beside their context.
        let show_title = !is_local;
        let sidebar_toggle = self.render_sidebar_toggle(cx);
        let commands = self.render_commands_control(window, cx);
        let switcher = self.render_review_switcher(cx);
        // With nothing open, "No repository" is followed by the chevron to the
        // repositories visited, as a repository's own name is.
        let visited_switch = (self.active.is_none()
            && opening.is_none()
            && !self.local.read(cx).repositories().is_empty())
        .then(|| self.repository_switch_button(cx));
        let theme = cx.theme();
        let (context, provenance) = self.source_identity(cx);
        // A pull request that is open is named by the review switcher and its
        // own header. The source's name and "Extension data" are leftovers of
        // the source selector: the palette's "Source: …" rows still name the
        // source on screen.
        let in_forge_review =
            matches!(self.active, Some(ActiveSource::Forge { .. })) && self.files_navigator(cx);
        let notice = match provenance {
            _ if in_forge_review => None,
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
            // The boards' 36 px bar.
            .h(rems(3.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.font_family.clone())
            .child(sidebar_toggle)
            .child(titlebar_divider(cx))
            .when(show_title, |this| {
                this.child(
                    div()
                        .id("proofread-title")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(APP_NAME)
                        .text_base()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(APP_NAME),
                )
            })
            .children(local_context)
            .child(switcher)
            .when(!is_local && !in_forge_review && opening.is_none(), |this| {
                this.child(
                    gpui_kit::base::h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .id("proofread-context")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(context.to_owned())
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(context.to_owned()),
                        )
                        .children(visited_switch),
                )
            })
            .when(self.state_unavailable, |this| {
                this.child(
                    div()
                        .id("proofread-state-unavailable")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(STATE_UNAVAILABLE_NOTICE)
                        .text_size(proofread_theme::SMALL)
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
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
            })
            .child(div().flex_1().min_w_0())
            .child(commands)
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
            return self.column_body(window, cx);
        }
        // The first connect to a host, or the first after an update, installs
        // the helper there before anything can be read (U7). It says so where
        // the history will be, whatever the window showed before.
        if let Some(alias) = self.host_setting_up(cx) {
            return history_message(
                "proofread-repository-opening",
                &format!("Setting up {alias}…"),
                false,
                false,
                cx,
            );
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
                                    this.browse_for_repository(window, cx);
                                })),
                        )
                        .child(
                            Button::new("proofread-empty-open-remote")
                                .ghost()
                                .small()
                                .tab_stop(false)
                                .label(open_repository::REMOTE_ACTION)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_remote_form(window, cx);
                                })),
                        )
                        .children(self.render_visited_repositories(cx))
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
                    self.comparison_list_body(review_source::sample_sections(review), cx)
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
                self.comparison_list_body(review_source::forge_sections(&reviews), cx)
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
            /// A repository on another host that could not be opened: the
            /// host may be back on the next try.
            RemoteFailed {
                address: String,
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
                problem: Option<String>,
                notice: Option<String>,
            },
            /// The reviewer hid every ref, so no tip is walked.
            AllHidden,
            Closed,
        }
        let view = {
            let local = self.local.read(cx);
            match local.state() {
                LocalRepositoryState::Closed => LocalView::Closed,
                LocalRepositoryState::Opening { path } => {
                    LocalView::Opening(path.display().to_string())
                }
                LocalRepositoryState::Failed { path, problem } => {
                    match local.unsettled_location() {
                        Some(location @ RepositoryLocation::Remote(_)) => LocalView::RemoteFailed {
                            address: location.display(),
                            problem: problem.clone(),
                        },
                        _ => LocalView::Failed {
                            path: path.display().to_string(),
                            problem: problem.clone(),
                        },
                    }
                }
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
                    if history.is_empty()
                        && !*has_more
                        && problem.is_none()
                        && local.target().is_none()
                        && !local.hidden_refs().is_empty()
                    {
                        LocalView::AllHidden
                    } else if history.is_empty() && !*has_more && local.is_unborn() {
                        LocalView::Unborn {
                            name: summary.display_name(),
                            head: local_git::head_label(summary.head()),
                        }
                    } else {
                        LocalView::Ready {
                            rows: history.len(),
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
            LocalView::RemoteFailed { address, problem } => {
                let retry = Button::new("proofread-repository-retry")
                    .small()
                    .outline()
                    .label("Retry")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.retry_repository(cx)))
                    .into_any_element();
                history_message_with(
                    "proofread-repository-unusable",
                    &format!("{address} could not be opened: {problem}"),
                    true,
                    Some(retry),
                    cx,
                )
            }
            LocalView::Unborn { name, head } => history_message(
                "proofread-repository-unborn",
                &format!(
                    "{name} has no commits yet ({head}). Commit something in Git, or open another repository."
                ),
                false,
                true,
                cx,
            ),
            LocalView::AllHidden => self.all_hidden_body(cx),
            LocalView::Ready {
                rows,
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
                self.local_graph_body(rows, notice, window, cx)
            }
        }
    }

    /// The list when every ref is hidden: why it is empty, and the way back.
    fn all_hidden_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let text = "Every branch, remote and tag is hidden.";
        div()
            .id("proofread-history-body")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .p_3()
                    .child(
                        div()
                            .id("proofread-history-all-hidden")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(text)
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(text),
                    )
                    .child(
                        Button::new("proofread-history-show-all")
                            .small()
                            .outline()
                            .label("Show all")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.show_every_ref(cx);
                            })),
                    ),
            )
            .into_any_element()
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
            .map(|row| row.graph().lanes())
            .max()
            .unwrap_or(1);
        // The list is as long as the whole history, read or not, so its
        // scrollbar measures all of it and can be dragged past what was read.
        let length = self.local.read(cx).history_rows().max(rows);
        let sizes = {
            let mut kept = self.history_sizes.borrow_mut();
            if kept.len() != length || kept.first().is_some_and(|row| row.height != row_height) {
                *kept = Rc::new(vec![size(gpui_kit::Pixels::ZERO, row_height); length]);
            }
            kept.clone()
        };
        let scroll = self.history_scroll.clone();
        let entity = cx.entity();
        let list = v_virtual_list(
            entity,
            "proofread-commit-list",
            sizes,
            move |this, range, window, cx| {
                // The history is read ahead of the reader: once the rows in
                // view come within half a page of the last commit read, the
                // history is read through half a page past them. Scrolling
                // reads a page at a time; a jump down the scrollbar reads
                // everything above where it lands in one read, because each
                // row's graph is decided by the rows above it. The read starts
                // after this frame because a frame only lays rows out.
                let through = range.end + HISTORY_PAGE_SIZE / 2;
                let read = this.local.read(cx);
                if through >= read.graph_rows().len() && read.ready_for_next_page() {
                    cx.defer_in(window, move |this, _, cx| {
                        this.local
                            .update(cx, |local, cx| local.read_through(through, cx))
                    });
                }
                let on_select: history::SelectHandler =
                    Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                        this.select_comparison(id.clone(), cx)
                    }));
                let on_extend: history::SelectHandler =
                    Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                        this.extend_range_to(id.clone(), cx)
                    }));
                let chosen_range = this.range_choice(cx);
                let local = this.local.read(cx);
                let entries = local.history_entries();
                let graph = local.graph_rows();
                // The ref the checkout stands on, named as a row's refs are.
                let checked_out = local
                    .summary()
                    .and_then(|summary| crate::local_git::checked_out_ref(summary.head()));
                let selected = this.selected.clone();
                let list_has_keyboard = this.history_focus.contains_focused(window, cx);
                let pulse = this.reveal_pulse.clone();
                let keyboard = this.row_menu_focus.clone();
                let quiet = this.open_menu.is_some();
                let menu_target = this.open_menu.as_ref().and_then(|open| open.target.clone());
                let preview = this
                    .open_menu
                    .as_ref()
                    .map(|open| open.preview.clone())
                    .unwrap_or_default();
                let column = this
                    .split
                    .read(cx)
                    .sizes()
                    .get(usize::from(this.sidebar_shown()))
                    .copied()
                    .unwrap_or(rems(this.history_width_rem).to_pixels(window.rem_size()));
                let view = cx.entity();
                let now = proofread_clock::Clock::now(cx);
                let mut built = Vec::with_capacity(range.len());
                for index in range {
                    let (entry, graph_row) = match graph.get(index) {
                        Some(HistoryRow::Uncommitted { id, graph }) => {
                            let Some((checkout, changes)) = local
                                .dirty_checkout(id)
                                .and_then(|checkout| Some((checkout, checkout.dirty()?)))
                            else {
                                built.push(history::unread_row(index, window));
                                continue;
                            };
                            built.push(history::uncommitted_row(
                                id,
                                &checkout.title(),
                                &crate::local_git::uncommitted::counts(changes),
                                graph,
                                gutter_lanes,
                                history::UncommittedSelection {
                                    selected: selected.as_ref() == Some(id),
                                    list_has_keyboard,
                                    on_select: on_select.clone(),
                                },
                                window,
                                cx,
                            ));
                            continue;
                        }
                        Some(HistoryRow::Commit { index: at, graph }) if entries.len() > *at => {
                            (&entries[*at], graph)
                        }
                        _ => {
                            built.push(history::unread_row(index, window));
                            continue;
                        }
                    };
                    built.push(history::commit_row(
                        entry,
                        graph_row,
                        gutter_lanes,
                        checked_out.as_deref(),
                        history::RowSelection {
                            selected: selected.as_ref() == Some(&entry.comparison_id()),
                            in_range: chosen_range
                                .as_ref()
                                .is_some_and(|chosen| chosen.tints(entry.oid())),
                            menu_target: menu_target.as_deref() == Some(entry.oid()),
                            previewed: preview.contains(entry.oid()),
                            list_has_keyboard,
                            pulse: pulse.as_ref() == Some(&entry.comparison_id()),
                            on_select: on_select.clone(),
                            on_extend: on_extend.clone(),
                        },
                        now,
                        &review_menu::row_menus(&view, entry.oid(), &keyboard),
                        history::RowHints { quiet, column },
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
        let trailing = (notice.is_some() || checkout_busy.is_some() || checkout_notice.is_some())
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
                                .text_size(proofread_theme::SMALL)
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
                                .text_size(proofread_theme::SMALL)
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
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.danger)
                                .child(notice),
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
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(list)
                    .vertical_scrollbar(&self.history_scroll),
            )
            .children(self.range_footer(cx))
            .children(trailing)
            .into_any_element()
    }

    /// The review outline a grouping plugin supplies, when one is available.
    ///
    /// It sits above whichever list is the navigator — the comparisons of a
    /// source, or the changed files of a branch review — so a plugin's groups
    /// stay reachable in both.
    pub(super) fn groups_outline(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                selected: self.review.selected_group.as_ref(),
                problem: self.review.group_problem.as_deref(),
                member: member.as_ref(),
                focus: &self.groups_focus,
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.comparison_list_body_with(sections, None, cx)
    }

    /// The comparison list, with an optional region-owned control after it.
    fn comparison_list_body_with(
        &self,
        sections: Vec<ReviewSection>,
        trailing: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("proofread-history-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(self.groups_outline(cx))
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
            "Review".to_owned()
        } else if self.follow.is_some() {
            follow::PANE_TITLE.to_owned()
        } else {
            HISTORY_PANE_TITLE.to_owned()
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-list-column",
                header_id: "proofread-list-column-header",
                title: title.into(),
                focus: &self.history_focus,
                key_context: if files {
                    FILES_KEY_CONTEXT
                } else {
                    HISTORY_KEY_CONTEXT
                },
                heading_band: true,
                heading: files.then(|| self.render_column_heading(cx)),
                // Opening a repository is the palette's command and Ctrl-O, not a
                // button in this pane's head.
                trailing: None,
            },
            body,
            cx,
        )
        // The changed-file list's commands: the same file and change steps the
        // diff owns, so they work from whichever pane has the keyboard.
        .on_action(cx.listener(|this, _: &ShowFirstFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_first_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowLastFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_last_file(cx))
        }))
        .on_action(cx.listener(|this, _: &FocusDiff, window, cx| {
            // Where the list is open over the diff, going into the diff closes it.
            this.close_narrow_list(window, cx);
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
        .on_action(
            cx.listener(|this, _: &OpenReviewMenu, window, cx| this.open_review_menu(window, cx)),
        )
        .on_action(cx.listener(|this, _: &ReviewSelection, window, cx| {
            this.review_range_or_open_menu(window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExtendRangeUp, _, cx| this.extend_range(false, cx)))
        .on_action(cx.listener(|this, _: &ExtendRangeDown, _, cx| this.extend_range(true, cx)))
        .on_action(cx.listener(|this, _: &ClearRange, _, cx| this.clear_range(cx)))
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

    /// The bar's control to follow the selected file through history, or to
    /// return from following it: offered where the commit's file can be
    /// followed, and while it is.
    fn follow_control(&self, cx: &App) -> Option<proofread_ui_reader::detail::FollowControl> {
        let following = self.follow.is_some();
        let can_follow = !following
            && self.review.branch.is_none()
            && self.shown_uncommitted().is_none()
            && self.active == Some(ActiveSource::Local)
            && self.detail.read(cx).has_comparison()
            && self.detail.read(cx).selected_file_path().is_some();
        (following || can_follow)
            .then_some(proofread_ui_reader::detail::FollowControl { following })
    }

    fn render_detail_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // What the last finding command said is shown in the diff's bar.
        let notice = self.review.findings.notice().map(str::to_owned);
        let follow = self.follow_control(cx);
        self.detail.update(cx, |detail, cx| {
            detail.set_notice(notice, cx);
            detail.set_follow(follow, cx);
        });
        // A range selected in the history is summed up in place of the
        // header of the commit it ends on, even before that commit is read.
        let body = if let Some((choice, item)) = self.range_menu_item(cx) {
            div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.render_resume_notice(window, cx))
                .child(self.range_summary(&choice, item, cx))
                .child(self.comparison_region(window))
                .child(self.plugin_slot.clone())
                .into_any_element()
        } else {
            match self.selected_entry(cx) {
                Some(entry) => div()
                    .id("proofread-detail-body")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children(self.render_resume_notice(window, cx))
                    .map(|column| {
                        let header = self.render_metadata(&entry, cx);
                        let comparison = self.comparison_region(window);
                        if let SelectedEntry::Local(commit) = &entry {
                            column.child(commit_page::CommitPage {
                                id: commit.metadata().id().to_owned(),
                                header,
                                comparison: comparison.into_any_element(),
                                detail: self.detail.clone(),
                            })
                        } else {
                            column.child(header).child(comparison)
                        }
                    })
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
                    .children(self.render_resume_notice(window, cx))
                    .child(self.comparison_region(window))
                    .child(self.plugin_slot.clone())
                    .into_any_element(),
                None => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children(self.render_resume_notice(window, cx))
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
            }
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-main-area",
                header_id: "proofread-main-area-header",
                title: DETAIL_PANE_TITLE.into(),
                focus: &self.detail_focus,
                key_context: DETAIL_KEY_CONTEXT,
                heading: None,
                // Reading a comparison, the main area is its bar and its diff:
                // the region keeps its name, and no band repeats it.
                heading_band: self.follow.is_none() && !self.detail.read(cx).has_comparison(),
                trailing: None,
            },
            body,
            cx,
        )
        .on_action(cx.listener(|this, _: &FocusFileList, window, cx| {
            this.focus_file_list(window, cx);
        }))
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
                provider.is_source() || active_provider.as_deref() == Some(provider.id())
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
                label: name,
                selected: self.active == Some(ActiveSource::Local),
                kind: SourceKind::Repository,
            });
        }
        options.push(SourceOption {
            label: "Sample review".to_owned(),
            selected: self.active == Some(ActiveSource::Sample),
            kind: SourceKind::Sample,
        });
        for provider in providers {
            let id = provider.id().to_owned();
            options.push(SourceOption {
                label: provider.title().to_owned(),
                selected: active_provider.as_deref() == Some(id.as_str()),
                kind: SourceKind::Forge(id),
            });
        }
        Some(options)
    }

    fn choose_source(&mut self, kind: SourceKind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            SourceKind::Repository => self.change_to_repository(window, cx),
            SourceKind::Sample => self.select_sample_source(window, cx),
            SourceKind::Forge(id) => self.select_forge_source(&id, window, cx),
        }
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
                let commits = self.review.description_open.then(|| self.commits_view(cx));
                // A single review's identity is in the header above the regions;
                // a source that lists several keeps it in this band.
                let identity = (!self.files_navigator(cx))
                    .then(|| review_header::forge_header_identity(review, cx));
                render_forge_metadata(
                    review,
                    comparison,
                    ForgeBandState {
                        identity,
                        description_open: self.review.description_open,
                        commits,
                        check_unsupported_by: unsupported.as_deref(),
                        file_problem,
                    },
                    cx,
                )
            }
            SelectedEntry::Local(description) => {
                let state = self.band_state(cx);
                let totals = self.detail.read(cx).change_totals();
                let continues = self.continuing_review(cx).is_some()
                    && !self.menu_default_is_the_continued_review(cx);
                let commit = description.metadata().id();
                let review = review_menu::review_menu_button(commit.to_owned(), cx.entity());
                let hidden_in = self.hiding_refs(commit, cx);
                render_commit_metadata(
                    description,
                    &state,
                    totals,
                    CommitCommands {
                        continues,
                        review,
                        hidden_in,
                    },
                    cx,
                )
            }
            SelectedEntry::Uncommitted => self.render_uncommitted_header(cx),
            SelectedEntry::Branch => match &self.review.branch {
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
                    .text_size(proofread_theme::SMALL)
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
                    .text_base()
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
                            .text_size(proofread_theme::SMALL)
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
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(target),
            )
            .into_any_element()
    }

    fn render_workspace(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Region geometry is expressed in rems so it follows the application's
        // base font; the split itself owns clamping and distribution.
        let rem = window.rem_size();
        let sidebar_shown = self.sidebar_shown();
        let sidebar_width = self.effective_sidebar_width(window);
        // A fixed list column keeps its chosen width across compositor resizes,
        // but must still leave the main area reachable in a smaller window.
        // This is a live layout bound, never a new persisted preference.
        let taken = if sidebar_shown {
            sidebar_width
        } else {
            gpui_kit::Pixels::ZERO
        };
        let finish_open = self.finish_is_open(cx);
        // The Finish review panel is the last region while it is open. When
        // the window cannot hold it beside the list column and a diff of useful
        // width, it takes the window's width (board E5).
        if finish_open && !self.finish_fits(window) {
            return div()
                .id("proofread-workspace")
                .test_support()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                // The diff is not drawn, but it stays in the tree: what a
                // plugin's surface in it asks of the host is still answered.
                .child(
                    div()
                        .flex_shrink_0()
                        .w(gpui_kit::Pixels::ZERO)
                        .overflow_hidden()
                        .child(self.render_detail_pane(window, cx)),
                )
                .children(self.render_finish_panel(cx))
                .into_any_element();
        }
        let finish_taken = if finish_open {
            crate::FINISH_MIN_WIDTH.to_pixels(rem)
        } else {
            gpui_kit::Pixels::ZERO
        };
        // While the Finish review panel is open it takes room from the diff's
        // comfortable width; the diff keeps its own minimum.
        let floor = if finish_open {
            DETAIL_MIN_WIDTH
        } else {
            Self::main_area_floor(self.files_navigator(cx))
        };
        let history_max =
            (window.viewport_size().width - taken - finish_taken - floor.to_pixels(rem))
                .max(HISTORY_MIN_WIDTH.to_pixels(rem));
        // In a branch review the diff is the work: a window too narrow to keep
        // the file list beside a diff of useful width gives the list's column to
        // the diff. The files are not lost — the picker and its command list the
        // same ones — so this is a different presentation, not a missing one.
        if self.files_navigator(cx) && !self.list_column_fits(window) {
            return div()
                .id("proofread-workspace")
                .test_support()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .when(sidebar_shown, |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .w(sidebar_width)
                            .border_r_1()
                            .border_color(cx.theme().border)
                            .child(self.render_sidebar(window, cx)),
                    )
                })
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
                    .on_resize(cx.listener(
                        move |this, state: &Entity<ResizableState>, window, cx| {
                            let sizes = state.read(cx).sizes().clone();
                            let near = |a: Pixels, b: Pixels| (a - b).abs() < px(1.); // house-lint: allow raw-px one-pixel tolerance of a layout comparison
                            if this.sidebar_shown()
                                && let Some(width) = sizes.first().copied()
                                && !near(width, this.effective_sidebar_width(window))
                            {
                                this.commit_sidebar_width(width, window, cx);
                            }
                            if let Some(width) = sizes.get(1).copied()
                                && !near(
                                    width,
                                    this.effective_history_width(window, floor)
                                        .to_pixels(window.rem_size()),
                                )
                            {
                                this.commit_pane_width(width, window, cx);
                            }
                        },
                    ))
                    .child(
                        resizable_panel()
                            .visible(sidebar_shown)
                            .size(sidebar_width)
                            .fixed()
                            .size_range(
                                crate::SIDEBAR_MIN_WIDTH.to_pixels(rem)
                                    ..(window.viewport_size().width
                                        - HISTORY_MIN_WIDTH.to_pixels(rem)
                                        - DETAIL_MIN_WIDTH.to_pixels(rem))
                                    .max(crate::SIDEBAR_MIN_WIDTH.to_pixels(rem)),
                            )
                            .child(self.render_sidebar(window, cx)),
                    )
                    .child(
                        resizable_panel()
                            .size(self.effective_history_width(window, floor).to_pixels(rem))
                            // Keep the reviewer's width when the compositor
                            // configures the window after its first frame. Kit
                            // still allows dragging this fixed panel's handle.
                            .fixed()
                            .size_range(HISTORY_MIN_WIDTH.to_pixels(rem)..history_max)
                            .child(self.render_history_pane(window, cx)),
                    )
                    .child(
                        resizable_panel()
                            .size_range(floor.to_pixels(rem)..Pixels::MAX)
                            .child(self.render_detail_pane(window, cx)),
                    )
                    .child(
                        resizable_panel()
                            .visible(finish_open)
                            .size(crate::FINISH_INITIAL_WIDTH.to_pixels(rem))
                            .fixed()
                            .size_range(
                                crate::FINISH_MIN_WIDTH.to_pixels(rem)
                                    ..(window.viewport_size().width
                                        - taken
                                        - HISTORY_MIN_WIDTH.to_pixels(rem)
                                        - floor.to_pixels(rem))
                                    .max(crate::FINISH_MIN_WIDTH.to_pixels(rem)),
                            )
                            .child(
                                self.render_finish_panel(cx)
                                    .unwrap_or_else(|| div().into_any_element()),
                            ),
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
            if self.files_navigator(cx) && !self.list_column_fits(window) {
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
        if self.narrow_review(window, cx)
            && !self.review.narrow_list
            && self.history_focus.is_focused(window)
        {
            self.detail_focus.focus(window, cx);
        }
        self.follow_window_width(window, cx);
        self.sync_narrow_list(window, cx);
        self.take_back_stray_keyboard(window, cx);
        // The sidebar's "3 new" counts are read in the background.
        if self.sidebar_shown() {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.prepare_since(cx)));
        }
        // Where the file list or the picker is the navigator, each file says
        // for itself that it has no text diff.
        let listed = self.files_navigator(cx);
        let history = self.reading_a_commit();
        // The Finish review panel takes its width out of the reader while it is
        // open, so the diff's room for two sides is measured beside it.
        let room = self.main_area_fits_split(window, listed, self.finish_is_open(cx));
        let narrow = self.narrow_bar(window, cx);
        self.detail.update(cx, |detail, _| {
            detail.set_narrow(narrow);
            detail.set_files_listed(listed);
            detail.set_history(history);
            detail.set_room_for_split(room);
        });
        // The host may have changed since its observers last ran: a frame drawn
        // in the same update as the change must offer what the host offers now.
        self.push_reader_plugin_inputs(cx);
        // The Finish review panel draws from what the window holds now, as the
        // reader does.
        self.push_finish_inputs(cx);
        // What the Finish review panel shows is the prepared request, so a
        // verdict, tick or update it has not asked about yet is asked about now.
        if self.finish_is_stale(cx) {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.prepare_finish(cx)));
        }
        // The handoff side shows the document that answers what is ticked and
        // written, so a tick, a pause in typing or a moved review it has not
        // asked about yet is asked about now.
        if self.handoff_is_stale(cx) {
            cx.defer_in(window, |this, window, cx| this.advance_handoff(window, cx));
        }
        // Every command's key goes through the registry, so the palette and the
        // keys run the same code.
        let window_element = div()
            .id("proofread-window")
            .test_support()
            .track_focus(&self.root_focus)
            .key_context(WORKSPACE_KEY_CONTEXT);
        let window_element = commands::bind_command_keys(window_element, cx);
        let theme = cx.theme();
        window_element
            .on_action(
                cx.listener(|this, _: &crate::OpenCommandPalette, window, cx| {
                    this.open_command_palette(window, cx);
                }),
            )
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_chrome(window, cx))
            .children(self.render_review_header(window, cx))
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
    /// What a checkout has not committed.
    Uncommitted,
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
/// What the header says of a pull request, whole: its name and context and
/// each revision it is pinned to.
fn forge_header_details(review: &ReviewMetadata) -> Vec<String> {
    let mut details = vec![format!(
        "{} · {}",
        review_header::forge_review_name(review),
        review.context()
    )];
    details.extend(review.revisions().iter().map(|revision| {
        format!(
            "{} {} · {}",
            revision.role(),
            revision.revision().name(),
            revision.revision().id()
        )
    }));
    details
}

/// What the bar of a pull request says beyond the review and its comparison.
struct ForgeBandState<'a> {
    /// The review's identity, when the band carries it: a source that lists
    /// several reviews has no header row above the regions. Such a band also
    /// carries the disclosure of the description and commits, which a review
    /// with the list column has under its "more" menu.
    identity: Option<(String, Vec<AnyElement>)>,
    description_open: bool,
    commits: Option<commits::CommitsView>,
    check_unsupported_by: Option<&'a str>,
    file_problem: Option<String>,
}

fn render_forge_metadata(
    review: &ReviewMetadata,
    comparison: &Comparison,
    state: ForgeBandState<'_>,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let ForgeBandState {
        identity,
        description_open,
        commits,
        check_unsupported_by,
        file_problem,
    } = state;
    let check = check_button(check_unsupported_by, cx);
    // What the header leaves out of a review, where the band carries the
    // review's identity and its disclosure.
    let details = (identity.is_some() && description_open)
        .then(|| review_header::forge_review_details(review, cx));
    let theme = cx.theme();
    let target = format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    );
    let has_description = !review.description().is_empty();
    let discloses = identity.is_some();
    // A review with its header above the regions has nothing to say here until
    // a note concerns it: the row of what it compares and its Check command is
    // gone, the command being in the palette.
    if !discloses
        && file_problem.is_none()
        && comparison.files_note().is_none()
        && comparison.modes_known()
        && !(has_description && description_open)
        && commits.is_none()
    {
        return div().into_any_element();
    }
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
        .when_some(identity, |this, (title, facts)| {
            this.child(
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
                            .aria_label(title.clone())
                            .min_w_0()
                            .flex_1()
                            .flex_basis(gpui_kit::Pixels::ZERO)
                            .line_clamp(2)
                            .text_base()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .children(facts),
            )
        })
        .when(discloses, |this| {
            this.child(
                // What the review compares, with the commands that belong to the
                // bar. Who and what it is lies in the header above, or in the row
                // above when the source lists several reviews.
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("proofread-comparison-target")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(target.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(target),
                    )
                    .child(check)
                    .when(discloses, |this| {
                        this.child(
                            Button::new("proofread-review-description-toggle")
                                .small()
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
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.toggle_review_context(window, cx)
                                })),
                        )
                    }),
            )
        })
        .when_some(file_problem, |this, problem| {
            this.child(
                div()
                    .id("proofread-file-read-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .text_size(proofread_theme::SMALL)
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
                    .text_size(proofread_theme::SMALL)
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
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(MODES_UNKNOWN),
            )
        })
        .children(details)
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
                            .text_size(proofread_theme::SMALL)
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
            .small()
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
        .small()
        .ghost()
        .flex_shrink_0()
        .label("Check")
        .accessibility_label("Check for new revisions")
        .tooltip("Look for a newer revision of this review. Nothing on screen changes.")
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
    let recover = recover.then(|| {
        Button::new("proofread-forge-recover")
            .small()
            .outline()
            .label(SAMPLE_ACTION)
            .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx)))
            .into_any_element()
    });
    history_message_with(id, text, alert, recover, cx)
}

/// A history region that says `text`, with `action` under it when there is
/// something to do about it.
fn history_message_with(
    id: &'static str,
    text: &str,
    alert: bool,
    action: Option<AnyElement>,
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
        .text_size(proofread_theme::SMALL)
        .text_color(if alert {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(div().min_w_0().whitespace_normal().child(text.to_owned()));
    if let Some(action) = action {
        column = column.child(action);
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
    /// The key context the pane's commands dispatch in.
    key_context: &'static str,
    /// What stands in the heading band in place of the title: a review's tab
    /// strip.
    heading: Option<gpui_kit::AnyElement>,
    /// A region-owned control bank at the trailing edge of the heading band.
    trailing: Option<gpui_kit::AnyElement>,
    /// Whether the heading band is drawn. The region keeps its name either way.
    heading_band: bool,
}

/// One pane: a heading band and a body owned by `body`.
fn render_pane(
    spec: PaneSpec<'_>,
    body: impl IntoElement,
    cx: &App,
) -> impl gpui_kit::StatefulInteractiveElement + IntoElement {
    let theme = cx.theme();
    div()
        .id(spec.pane_id)
        .role(Role::Region)
        .test_support()
        .track_focus(spec.focus)
        .tab_stop(true)
        // Focus is shown on the row, line or control inside the pane,
        // never as a frame around the whole region.
        .key_context(spec.key_context)
        .aria_label(spec.title.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .when(spec.heading_band, |this| {
            this.child(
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
                    .text_base()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .map(|this| match spec.heading {
                        Some(heading) => this.child(heading),
                        None => this
                            .child(div().min_w_0().truncate().child(spec.title))
                            .child(div().flex_1()),
                    })
                    .when_some(spec.trailing, |this, trailing| this.child(trailing)),
            )
        })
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

/// What the commit band's first row offers besides the commit's identity.
struct CommitCommands {
    /// Whether "Continue review" leads into a review in progress.
    continues: bool,
    /// The Review menu's button.
    review: AnyElement,
    /// The refs that hold the commit when every one of them is hidden from the
    /// graph: the commit says so, and Show brings them back.
    hidden_in: Option<Vec<String>>,
}

/// The metadata band for a commit read from a repository.
///
/// It is the same band the sample review uses — identity, attribution, subject,
/// full message, and the explicit comparison target — so both sources read
/// alike. The whole band scrolls away above the comparison.
///
/// A commit with more than one parent also offers the parent choices here: the
/// target line above them names the comparison being shown, the one being
/// prepared, or the one that could not be read, and each choice is the parent's
/// own identity rather than a position in a list.
fn render_commit_metadata(
    description: &CommitDescription,
    state: &LocalBandState,
    totals: Option<ChangeTotals>,
    commands: CommitCommands,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let CommitCommands {
        continues,
        review,
        hidden_in,
    } = commands;
    let metadata = description.metadata();
    let now = proofread_clock::Clock::now(cx);
    let age = proofread_clock::relative(now, metadata.authored_seconds());
    let attribution = format!("{} · {age}", metadata.author());
    let attribution_name = format!("{attribution} · authored {}", metadata.authored_at());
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
    let body = metadata.body();
    let copy_id = metadata.id().to_owned();
    let mut band = div()
        .id("proofread-commit-metadata")
        .role(Role::Group)
        .test_support()
        .aria_label(metadata.subject().to_owned())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .child(
            // The subject, then the id and the way to copy it. The end of this
            // row is left free for the commands that belong to the commit.
            div()
                .px(review_header::HEADER_INSET)
                .h(review_header::TITLE_ROW_HEIGHT)
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-commit-subject")
                        .role(Role::Heading)
                        .test_support()
                        .min_w_0()
                        .flex_shrink_1()
                        .aria_label(metadata.subject().to_owned())
                        .truncate()
                        .tooltip({
                            let full = metadata.subject().to_owned();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                    .build(window, cx)
                            }
                        })
                        .text_size(proofread_theme::TITLE)
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(metadata.subject().to_owned()),
                )
                .child(
                    div()
                        .id("proofread-commit-id")
                        .test_support()
                        .flex_shrink_0()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .aria_label(metadata.short_id().to_owned())
                        .child(metadata.short_id().to_owned()),
                )
                .child(
                    // The Kit's button says a copy was made, for a moment, on
                    // itself. It remembers that by its place among the
                    // elements, so the commit's id is part of that place:
                    // another commit's header starts with nothing copied.
                    div()
                        .id(format!("proofread-commit-copy-of/{copy_id}"))
                        .flex_shrink_0()
                        .child(
                            Clipboard::new("proofread-commit-copy")
                                .small()
                                .accessibility_label("Copy the commit id")
                                .tooltip("Copy the full commit id")
                                .value(copy_id),
                        ),
                )
                // The commit's own commands, at the row's end: the reviews it
                // can start and, on a branch with a review in progress, the
                // way back into that review.
                .child(div().flex_1())
                .child(review)
                .when(continues, |this| {
                    this.child(
                        Button::new("proofread-continue-review")
                            .small()
                            .primary()
                            .flex_shrink_0()
                            .label("Continue review")
                            .tooltip(
                                "Return to the review in progress of the branch this commit is on, at \
                                 the revisions it was pinned to",
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.run_command("continue-review", window, cx);
                            })),
                    )
                }),
        )
        .child(
            // The facts: who, when, what it is compared against, how much.
            // The absolute date is in the time's tooltip and name.
            div()
                .id("proofread-commit-facts")
                .px(review_header::HEADER_INSET)
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .min_w_0()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .id("proofread-commit-attribution")
                        .test_support()
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .aria_label(attribution_name.clone())
                        .tooltip({
                            let date = format!("Authored {}", metadata.authored_at());
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(date.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(attribution),
                )
                .child(div().flex_shrink_0().child("·"))
                .child(
                    div()
                        .id("proofread-comparison-target")
                        .role(Role::Label)
                        .test_support()
                        .flex_shrink_1()
                        .min_w_0()
                        .aria_label(target.clone())
                        .truncate()
                        .child(target),
                )
                .when_some(totals, |this, totals| {
                    this.child(div().flex_shrink_0().child("·"))
                        .child(render_change_totals(totals, cx))
                })
                .when_some(hidden_in, |this, refs| {
                    this.child(div().flex_shrink_0().child("·"))
                        .child(
                            div()
                                .id("proofread-commit-hidden")
                                .role(Role::Status)
                                .test_support()
                                .flex_shrink_0()
                                .aria_label("Hidden from the graph")
                                .child("Hidden from the graph"),
                        )
                        .child(
                            Button::new("proofread-commit-show")
                                .small()
                                .ghost()
                                .flex_shrink_0()
                                .label("Show")
                                .tooltip("Show the refs that hold this commit in the graph again")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.show_refs(&refs, cx);
                                })),
                        )
                }),
        );
    if !body.is_empty() {
        band = band.child(
            div().px(review_header::HEADER_INSET).mt_1().child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(body.to_owned())
                    .max_w(rems(60.))
                    .whitespace_normal()
                    .text_base()
                    .text_color(cx.theme().foreground)
                    .child(body.to_owned()),
            ),
        );
    }
    if description.parents().len() > 1 {
        band = band.child(render_parent_choices(description, state, cx));
    }
    band.into_any_element()
}

/// The bar under a commit's header: how many files it changes and how many
/// lines it adds and removes.
///
/// The ends of the bar are left free for the switches that choose how the
/// changes are read.
fn render_change_totals(totals: ChangeTotals, cx: &mut Context<Proofread>) -> AnyElement {
    let theme = cx.theme();
    div()
        .id("proofread-commit-totals")
        .role(Role::Group)
        .test_support()
        .aria_label(totals.sentence())
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .text_size(proofread_theme::SMALL)
        .child(div().text_color(theme.muted_foreground).child(format!(
            "{} file{}",
            totals.files,
            if totals.files == 1 { "" } else { "s" }
        )))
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
        .into_any_element()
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
                .small()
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
        .px(review_header::HEADER_INSET)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_size(proofread_theme::SMALL)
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

fn titlebar_divider(cx: &App) -> impl IntoElement {
    div().w_px().h_4().flex_shrink_0().bg(cx.theme().border)
}

/// The name navigates; the separate chevron opens the picker. Only the name
/// of the place on screen has a selection fill.
fn place_control(
    id: &'static str,
    name: &'static str,
    go: Button,
    choose: Button,
    shrink: f32,
    cx: &App,
) -> AnyElement {
    // Keep the text metrics fixed when switching places so neither picker moves.
    let selected = go.is_selected();
    let go = go.font_semibold().when(!selected, |button| {
        button.text_color(cx.theme().muted_foreground)
    });
    div()
        .id(id)
        .role(Role::Group)
        .test_support()
        .aria_label(name)
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .child(go.min_w_0().flex_shrink(1.))
        .child(titlebar_divider(cx))
        .child(choose.flex_shrink_0())
        .flex_shrink(shrink)
        .into_any_element()
}

/// A picker row's state word: drawn as a tag when it asks for the reader,
/// as quiet text when it only says where something stands.
/// `text` with each case-insensitive occurrence of `query` in `colour`: the
/// palette filters by substring, so this marks what made the row match.
fn highlight_query(text: &str, query: &str, colour: gpui_kit::Hsla) -> gpui_kit::StyledText {
    let style = gpui_kit::HighlightStyle {
        color: Some(colour),
        font_weight: Some(gpui_kit::FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let highlights = match_ranges(text, query)
        .into_iter()
        .map(|range| (range, style))
        .collect::<Vec<_>>();
    gpui_kit::StyledText::new(text.to_owned()).with_highlights(highlights)
}

/// The byte ranges of `text` that equal `query` ignoring case, left to right
/// and without overlaps.
fn match_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut ranges = Vec::new();
    if query.is_empty() {
        return ranges;
    }
    let mut next = 0;
    for (start, _) in text.char_indices() {
        if start < next {
            continue;
        }
        let mut wanted = query.iter();
        let mut end = None;
        'text: for (offset, character) in text[start..].char_indices() {
            for lower in character.to_lowercase() {
                if wanted.next() != Some(&lower) {
                    break 'text;
                }
            }
            if wanted.len() == 0 {
                end = Some(start + offset + character.len_utf8());
                break;
            }
        }
        if let Some(end) = end {
            ranges.push(start..end);
            next = end;
        }
    }
    ranges
}

fn render_badge(badge: Badge, cx: &App) -> AnyElement {
    if badge.loud {
        gpui_kit::component::tag::Tag::warning()
            .small()
            .rounded_full()
            .flex_shrink_0()
            .child(badge.words)
            .into_any_element()
    } else {
        div()
            .flex_shrink_0()
            .text_size(proofread_theme::SMALL)
            .text_color(cx.theme().muted_foreground)
            .child(badge.words)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::match_ranges;

    const NONE: Vec<std::ops::Range<usize>> = Vec::new();

    #[test]
    fn a_palette_row_marks_each_case_insensitive_occurrence_of_the_query() {
        assert_eq!(
            match_ranges("Review pull request…", "re"),
            vec![0..2, 12..14usize]
        );
        assert_eq!(match_ranges("Go to file", "TO"), vec![3..5usize]);
        assert_eq!(match_ranges("Go to file", ""), NONE);
        assert_eq!(match_ranges("Go to file", "files"), NONE);
        // Byte ranges stay on character boundaries past a wide character.
        assert_eq!(match_ranges("Æble · file", "file"), vec![9..13usize]);
    }
}

/// Whether Retry under a repository that could not be opened asks for the
/// review being brought back rather than the repository: a branch review
/// reopens its checkout itself, but a pull request's is read from its forge,
/// so a checkout that failed under one is opened again by itself.
fn retries_the_resume(resuming: bool, pull_request: bool, open_failed: bool) -> bool {
    resuming && !(pull_request && open_failed)
}

#[cfg(test)]
mod retry_tests {
    use super::retries_the_resume;

    #[test]
    fn retry_under_a_failed_checkout_of_a_pull_request_opens_the_checkout_again() {
        assert!(!retries_the_resume(true, true, true));
        assert!(
            retries_the_resume(true, true, false),
            "the forge is asked again"
        );
        assert!(
            retries_the_resume(true, false, true),
            "a branch review reopens it"
        );
        assert!(!retries_the_resume(false, false, true));
    }
}

/// Comparison reads that finish after the workspace asked for another one.
///
/// The normal path cancels the task that ran a superseded read. These tests
/// take that cancellation away: a read is held instead of run and its
/// completion is delivered by hand, at the same `finish_*` boundary a
/// background answer arrives at, after a real navigation through the window.
/// Whatever the planner sees here is what a completion that outlived its task
/// would do.
#[cfg(test)]
mod stale_reads {
    use super::*;

    use std::future::Future as _;
    use std::task::{Context as PollContext, Poll, Waker};
    use std::time::{Duration, Instant};

    use gpui_kit::{AnyWindowHandle, TestAppContext};
    use proofread_comparison::{BranchComparisonMode, PinnedRevision};
    use proofread_git::BranchRequest;

    /// A repository with a linear `main` and two branches from its middle, so
    /// two branch comparisons and two adjacent commits are all different reads.
    /// Both branches append their own line to `a.txt`, so the two comparisons
    /// change a file of the same path.
    ///
    /// ```text
    /// root --- base --- main
    ///             \--- topic
    ///             \--- other
    /// ```
    struct Repository {
        directory: tempfile::TempDir,
        sources: tempfile::TempDir,
        main: String,
        topic: String,
        other: String,
    }

    fn signature(seconds: i64) -> git2::Signature<'static> {
        git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(seconds, 60),
        )
        .expect("a signature")
    }

    fn tree<'repo>(
        repository: &'repo git2::Repository,
        files: &[(&str, &str)],
    ) -> git2::Tree<'repo> {
        let mut builder = repository.treebuilder(None).expect("a tree builder");
        for (path, content) in files {
            let blob = repository.blob(content.as_bytes()).expect("a blob");
            builder.insert(*path, blob, 0o100644).expect("a tree entry");
        }
        repository
            .find_tree(builder.write().expect("a tree"))
            .expect("a tree")
    }

    impl Repository {
        fn new() -> Self {
            let directory = tempfile::TempDir::new().expect("a temporary directory");
            let sources = tempfile::TempDir::new().expect("a temporary directory");
            std::fs::create_dir_all(sources.path().join("plugins")).unwrap();
            std::fs::create_dir_all(sources.path().join("data")).unwrap();
            let mut options = git2::RepositoryInitOptions::new();
            options.initial_head("main");
            let repository =
                git2::Repository::init_opts(directory.path(), &options).expect("a repository");
            let root = repository
                .commit(
                    Some("refs/heads/main"),
                    &signature(1_709_543_520),
                    &signature(1_709_543_520),
                    "Open the workspace",
                    &tree(&repository, &[("a.txt", "one\n")]),
                    &[],
                )
                .expect("the root commit");
            let root_commit = repository.find_commit(root).expect("the root");
            let base = repository
                .commit(
                    Some("refs/heads/main"),
                    &signature(1_709_543_520 + 60),
                    &signature(1_709_543_520 + 60),
                    "Base work",
                    &tree(&repository, &[("a.txt", "one\ntwo\n")]),
                    &[&root_commit],
                )
                .expect("the second commit");
            let base_commit = repository.find_commit(base).expect("the second");
            let main = repository
                .commit(
                    Some("refs/heads/main"),
                    &signature(1_709_543_520 + 120),
                    &signature(1_709_543_520 + 120),
                    "Main tip",
                    &tree(
                        &repository,
                        &[("a.txt", "one\ntwo\n"), ("main.txt", "landed\n")],
                    ),
                    &[&base_commit],
                )
                .expect("the main tip");
            let topic = repository
                .commit(
                    Some("refs/heads/topic"),
                    &signature(1_709_543_520 + 180),
                    &signature(1_709_543_520 + 180),
                    "Propose the feature",
                    &tree(
                        &repository,
                        &[("a.txt", "one\ntwo\ntopic\n"), ("topic.txt", "proposal\n")],
                    ),
                    &[&base_commit],
                )
                .expect("the topic tip");
            let other = repository
                .commit(
                    Some("refs/heads/other"),
                    &signature(1_709_543_520 + 240),
                    &signature(1_709_543_520 + 240),
                    "Propose something else",
                    &tree(
                        &repository,
                        &[("a.txt", "one\ntwo\nother\n"), ("other.txt", "else\n")],
                    ),
                    &[&base_commit],
                )
                .expect("the other tip");
            Self {
                directory,
                sources,
                main: main.to_string(),
                topic: topic.to_string(),
                other: other.to_string(),
            }
        }

        /// The request two named branches make, pinned as the pickers pin them.
        fn request(&self, base: &str, head: &str) -> BranchRequest {
            let oid = |name: &str| match name {
                "main" => self.main.clone(),
                "topic" => self.topic.clone(),
                "other" => self.other.clone(),
                other => panic!("no branch {other}"),
            };
            BranchRequest::new(
                PinnedRevision::new(format!("refs/heads/{base}"), oid(base)),
                PinnedRevision::new(format!("refs/heads/{head}"), oid(head)),
                BranchComparisonMode::MergeBase,
            )
        }
    }

    /// Open the production window on empty extension sources.
    fn open_window(
        cx: &mut TestAppContext,
        repository: &Repository,
    ) -> (AnyWindowHandle, Entity<Proofread>) {
        open_window_at(cx, repository, false)
    }

    /// Open the production window with a state file beside the extension data,
    /// so a draft that a review leaves is still there when it is opened again.
    fn open_window_with_state(
        cx: &mut TestAppContext,
        repository: &Repository,
    ) -> (AnyWindowHandle, Entity<Proofread>) {
        open_window_at(cx, repository, true)
    }

    fn open_window_at(
        cx: &mut TestAppContext,
        repository: &Repository,
        keep_state: bool,
    ) -> (AnyWindowHandle, Entity<Proofread>) {
        cx.update(crate::init);
        let sources = ExtensionSources::at(
            repository.sources.path().join("plugins"),
            repository.sources.path().join("data"),
        );
        let opening = cx.update(|cx| {
            if keep_state {
                let state =
                    crate::state::StateStore::at(repository.sources.path().join("workspace.json"));
                crate::open_with_state(sources, Some(state), cx)
            } else {
                crate::open_without_state_directory(sources, cx)
            }
        });
        cx.run_until_parked();
        let mut opening = std::pin::pin!(opening);
        match opening
            .as_mut()
            .poll(&mut PollContext::from_waker(Waker::noop()))
        {
            Poll::Ready(opened) => opened.expect("the Proofread window opens"),
            Poll::Pending => panic!("the Proofread window did not open"),
        }
    }

    /// Run queued work and draw until `done` observes the expected state.
    fn settle(
        cx: &mut TestAppContext,
        view: &Entity<Proofread>,
        mut done: impl FnMut(&Proofread, &App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            cx.run_until_parked();
            if cx.update(|cx| done(view.read(cx), cx)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the workspace did not reach the expected state within 30 s");
    }

    fn open_repository(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        view: &Entity<Proofread>,
        repository: &Repository,
    ) {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.open_repository_at(
                    repository.directory.path().to_path_buf(),
                    super::open_repository::OpenOrigin::Chosen,
                    window,
                    cx,
                );
            });
        })
        .expect("open the repository");
        settle(cx, view, |view, cx| {
            view.local.read(cx).history_entries().len() >= 5
                && view.detail.read(cx).comparison().is_some()
        });
    }

    fn change_to_branch(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        view: &Entity<Proofread>,
        request: BranchRequest,
    ) {
        let changed = cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.change_to_branch(request, None, window, cx)
                })
            })
            .expect("the Proofread window");
        assert!(
            matches!(changed, Ok(true)),
            "the branch comparison is the review on screen"
        );
    }

    fn show_commit(cx: &mut TestAppContext, view: &Entity<Proofread>, commit: ComparisonId) {
        view.update(cx, |view, cx| {
            view.show_local_at(commit, ComparisonBase::FirstParent, cx);
        });
    }

    fn hold(cx: &mut TestAppContext, view: &Entity<Proofread>, reads: usize) {
        view.update(cx, |view, cx| {
            view.local
                .update(cx, |local, _| local.hold_next_reads(reads));
        });
    }

    fn held(cx: &mut TestAppContext, view: &Entity<Proofread>) -> usize {
        cx.update(|cx| view.read(cx).local.read(cx).held_reads())
    }

    fn deliver_failure(cx: &mut TestAppContext, view: &Entity<Proofread>, message: &str) {
        view.update(cx, |view, cx| {
            view.local
                .update(cx, |local, cx| local.deliver_held_failure(0, message, cx));
        });
        cx.run_until_parked();
    }

    fn shown(cx: &mut TestAppContext, view: &Entity<Proofread>) -> Option<ComparisonId> {
        cx.update(|cx| {
            view.read(cx)
                .detail
                .read(cx)
                .comparison()
                .map(|comparison| comparison.id().clone())
        })
    }

    fn failed(cx: &mut TestAppContext, view: &Entity<Proofread>) -> bool {
        cx.update(|cx| view.read(cx).detail.read(cx).has_failed())
    }

    fn selected(cx: &mut TestAppContext, view: &Entity<Proofread>) -> Option<ComparisonId> {
        cx.update(|cx| view.read(cx).selected.clone())
    }

    fn commit(cx: &mut TestAppContext, view: &Entity<Proofread>, subject: &str) -> ComparisonId {
        cx.update(|cx| {
            view.read(cx)
                .local
                .read(cx)
                .history_entries()
                .iter()
                .find(|entry| entry.subject() == subject)
                .map(|entry| entry.comparison_id())
                .unwrap_or_else(|| panic!("a history row named {subject}"))
        })
    }

    fn wait_for_commit(cx: &mut TestAppContext, view: &Entity<Proofread>, commit: &ComparisonId) {
        settle(cx, view, |view, cx| {
            view.detail
                .read(cx)
                .comparison()
                .is_some_and(|shown| shown.id() == commit)
        });
    }

    fn branch_is_current(
        cx: &mut TestAppContext,
        view: &Entity<Proofread>,
        request: &BranchRequest,
    ) -> bool {
        cx.update(|cx| {
            view.read(cx)
                .review
                .branch
                .as_ref()
                .is_some_and(|branch| branch.shown_request() == *request && branch.is_current())
        })
    }

    #[gpui_kit::test]
    fn a_branch_failure_read_before_another_branch_was_shown_is_dropped(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        let other = repository.request("main", "other");

        // The first comparison is read but its answer is held.
        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, topic.clone());
        assert_eq!(held(cx, &view), 1, "the first read is held");

        // Another branch is shown in its place.
        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        assert!(branch_is_current(cx, &view, &other));

        // The first branch's failure arrives after the second is on screen. It
        // belongs to the abandoned read, so it changes nothing.
        deliver_failure(cx, &view, "the first branch could not be read");
        assert_eq!(shown(cx, &view), Some(other.comparison_id()));
        assert_eq!(selected(cx, &view), Some(other.comparison_id()));
        assert!(!failed(cx, &view), "the first read's failure is not shown");
        assert!(branch_is_current(cx, &view, &other));

        // A failure for the read on screen does reach it: the held delivery is
        // real, and only an older read's answer is dropped.
        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, topic.clone());
        assert_eq!(held(cx, &view), 1);
        deliver_failure(cx, &view, "the branch on screen could not be read");
        assert!(failed(cx, &view), "the current read's failure is shown");
    }

    #[gpui_kit::test]
    fn a_branch_failure_read_before_the_same_branch_was_shown_again_is_dropped(
        cx: &mut TestAppContext,
    ) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        let other = repository.request("main", "other");

        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, topic.clone());
        assert_eq!(held(cx, &view), 1);

        // Another review, then the same branch at the same pins again: the same
        // request, a new visit.
        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        change_to_branch(cx, handle, &view, topic.clone());

        // The first visit's failure arrives while the second visit's read is
        // still on its way: the one moment the two reads are both current
        // requests for the same pins.
        deliver_failure(cx, &view, "the first visit could not be read");
        assert!(
            !failed(cx, &view),
            "the newer read is not replaced by the first visit's failure"
        );

        // The re-entered review's own read then succeeds and is what shows.
        wait_for_commit(cx, &view, &topic.comparison_id());
        assert_eq!(
            shown(cx, &view),
            Some(topic.comparison_id()),
            "the re-entered review keeps its comparison"
        );
        assert_eq!(
            selected(cx, &view),
            Some(topic.comparison_id()),
            "the selection of the re-entered review is intact"
        );
        assert!(!failed(cx, &view));
        assert!(branch_is_current(cx, &view, &topic));
    }

    #[gpui_kit::test]
    fn a_commit_failure_read_before_another_commit_was_shown_is_dropped(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let base = commit(cx, &view, "Base work");
        let main = commit(cx, &view, "Main tip");

        hold(cx, &view, 1);
        show_commit(cx, &view, base.clone());
        assert_eq!(held(cx, &view), 1);
        show_commit(cx, &view, main.clone());

        // The first commit's failure arrives while the second is being read.
        deliver_failure(cx, &view, "the first commit could not be read");
        assert!(!failed(cx, &view), "the first read's failure is not shown");

        wait_for_commit(cx, &view, &main);
        assert_eq!(shown(cx, &view), Some(main.clone()));
        assert_eq!(selected(cx, &view), Some(main));
        assert!(!failed(cx, &view));
    }

    #[gpui_kit::test]
    fn a_commit_failure_read_before_the_same_commit_was_shown_again_is_dropped(
        cx: &mut TestAppContext,
    ) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let base = commit(cx, &view, "Base work");
        let main = commit(cx, &view, "Main tip");

        hold(cx, &view, 1);
        show_commit(cx, &view, base.clone());
        assert_eq!(held(cx, &view), 1);
        show_commit(cx, &view, main.clone());
        wait_for_commit(cx, &view, &main);
        // Back to the same commit and baseline: the request repeats exactly,
        // and its read is still on its way.
        show_commit(cx, &view, base.clone());

        deliver_failure(cx, &view, "the first commit could not be read");
        assert!(
            !failed(cx, &view),
            "the repeated read is not replaced by the first one's failure"
        );

        wait_for_commit(cx, &view, &base);
        assert_eq!(
            shown(cx, &view),
            Some(base.clone()),
            "the re-selected commit keeps its comparison"
        );
        assert_eq!(
            selected(cx, &view),
            Some(base),
            "the selection of the re-selected commit is intact"
        );
        assert!(!failed(cx, &view));
    }

    #[gpui_kit::test]
    fn leaving_a_range_cancels_its_read_and_a_late_failure_is_dropped(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let base = commit(cx, &view, "Base work");
        let main = commit(cx, &view, "Main tip");

        // A range from the base to the main tip: its diff is a branch request of
        // its own, under the range's summary.
        hold(cx, &view, 1);
        view.update(cx, |view, cx| {
            view.range_anchor = Some(base.clone());
            view.selected = Some(main.clone());
            view.sync_range_diff(cx);
        });
        assert_eq!(held(cx, &view), 1, "the range's read is held");
        assert!(
            cx.update(|cx| view.read(cx).local.read(cx).preparing_branch().is_some()),
            "the range's comparison is being read"
        );

        // Leaving the range for its end alone stops the read nobody wants.
        view.update(cx, |view, cx| view.clear_range(cx));
        assert!(
            cx.update(|cx| view.read(cx).local.read(cx).preparing_branch().is_none()),
            "leaving the range cancels its comparison read"
        );
        wait_for_commit(cx, &view, &main);

        deliver_failure(cx, &view, "the range could not be read");
        assert_eq!(shown(cx, &view), Some(main.clone()));
        assert_eq!(selected(cx, &view), Some(main));
        assert!(!failed(cx, &view), "the range's late failure is not shown");
    }

    /// An action the reader asks for in the same turn as a switch, before
    /// another frame draws, is answered by the review whose drawing made it.
    ///
    /// Two branch reviews change a file of the same path, and each draft names
    /// its first finding `finding-1` and its one thread by the same id. So a
    /// control drawn for the review that was left names things the review now
    /// shown has too, and it must not act on them: it cannot remove B's
    /// finding, open its words for editing, ask a plugin action about it, write
    /// a new finding on B's line, or mark B's file Reviewed. The same goes for
    /// the open composer — Save, Discard, Close and the scope cannot take the
    /// words of the review now shown — and for the reply under a thread of the
    /// same id: it cannot be settled, posted or closed for B. An input drawn for
    /// the review now shown still works. The window hands the reader the new
    /// review in the switch itself; nothing is left for a frame to repair.
    #[gpui_kit::test]
    fn an_input_before_the_next_frame_acts_on_the_review_that_is_now_active(
        cx: &mut TestAppContext,
    ) {
        use proofread_comparison::Side;
        use proofread_review::{ComparisonContext, FindingTarget};
        use proofread_ui_reader::detail::{DetailAsk, DetailEvent};
        use proofread_ui_reader::pick::LinePick;

        /// What the open draft holds, by the name a finding is known by inside
        /// the draft and the words the reviewer wrote.
        fn drafted(view: &Proofread) -> Vec<(String, String)> {
            view.review
                .findings
                .draft()
                .map(|draft| {
                    draft
                        .findings()
                        .iter()
                        .map(|finding| {
                            (finding.id().as_str().to_owned(), finding.text().to_owned())
                        })
                        .collect()
                })
                .unwrap_or_default()
        }

        let repository = Repository::new();
        let (handle, view) = open_window_with_state(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        let other = repository.request("main", "other");

        // A's review keeps one private finding, on the file both reviews change.
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());
        let (a_key, a_file, a_path, a_id) = view.update(cx, |view, cx| {
            let scope = view.shown_scope(cx).expect("the branch is a review");
            let comparison = view
                .detail
                .read(cx)
                .comparison()
                .expect("the branch is shown")
                .clone();
            let file = comparison
                .files()
                .iter()
                .find(|file| file.path() == "a.txt")
                .expect("the branch changes a.txt")
                .id()
                .clone();
            let context = ComparisonContext::new(
                &comparison,
                scope.base_revision.clone(),
                scope.head_revision.clone(),
            );
            let id = view
                .review
                .findings
                .add(
                    "A's private note",
                    context,
                    FindingTarget::file(&comparison, &file).expect("a file of the comparison"),
                )
                .expect("a finding in A's draft");
            (scope.key.clone(), file, "a.txt".to_owned(), id)
        });

        // B has a finding of its own in its own draft: the name A's has, and on
        // the file of the same path.
        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        let (b_key, b_file, b_line, b_id) = view.update(cx, |view, cx| {
            let scope = view.shown_scope(cx).expect("the other branch is a review");
            let comparison = view
                .detail
                .read(cx)
                .comparison()
                .expect("the other branch is shown")
                .clone();
            let changed = comparison
                .files()
                .iter()
                .find(|file| file.path() == "a.txt")
                .expect("the branch changes a.txt");
            let file = changed.id().clone();
            // Both branches append a line to `a.txt`, so its third line is a
            // changed line of both comparisons.
            let line = 3;
            let context = ComparisonContext::new(
                &comparison,
                scope.base_revision.clone(),
                scope.head_revision.clone(),
            );
            let id = view
                .review
                .findings
                .add(
                    "B's private note",
                    context,
                    FindingTarget::file(&comparison, &file).expect("a file of the comparison"),
                )
                .expect("a finding in B's draft");
            (scope.key.clone(), file, line, id)
        });
        assert_ne!(a_key, b_key, "the two branches are two reviews");
        assert_eq!(
            a_id.as_str(),
            b_id.as_str(),
            "the two drafts name their finding the same"
        );
        assert_eq!(a_file, b_file, "and the file they change is named the same");

        // Re-enter A, so that the switch below leaves a draft of its own behind.
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());

        // The switch to B starts its read; the read's answer and the reader's
        // action arrive in one turn, before the frame that would draw B has.
        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, other.clone());
        assert_eq!(held(cx, &view), 1, "the other branch's read is held");
        struct Turn {
            findings_stale: bool,
            coverage_stale: bool,
            discussion_stale: bool,
            scope: Option<proofread_review_id::ReviewKey>,
            /// B's draft before any input: its finding, the notice the region
            /// says, and whether B's file is marked Reviewed.
            b_findings: Vec<(String, String)>,
            notice: Option<String>,
            b_marked: Option<bool>,
            /// The same, after A's controls were reached and before B's own.
            b_findings_after: Vec<(String, String)>,
            notice_after: Option<String>,
            b_marked_after: Option<bool>,
            composer_after: bool,
            /// Whether the region's own composer is open after B's own input.
            b_composer_open: bool,
            /// Whether B's composer survived A's own controls, and what B's
            /// draft held after them.
            b_composer_survived: bool,
            b_findings_after_composer: Vec<(String, String)>,
            /// Whether B's own discard closed the composer it drew.
            b_composer_closed: bool,
            /// B's unsent reply to the thread A's card also names, after A's
            /// reply controls were reached, and after B's own.
            b_reply_after: Option<String>,
            b_reply_settled: bool,
        }
        let turn: Rc<std::cell::RefCell<Option<Turn>>> = Rc::new(std::cell::RefCell::new(None));
        let slot = turn.clone();
        // What A's drawn controls carry: the review whose frame drew them, and
        // the names they were drawn with.
        let (a_key_drawn, a_id_drawn, a_path_drawn) = (a_key.clone(), a_id.clone(), a_path.clone());
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.local
                    .update(cx, |local, cx| local.deliver_held_branch_completion(0, cx));
                // The completion is an effect that runs before the next frame.
                // This callback is queued behind it, so it sees what the switch
                // handed the reader and can act before the frame draws.
                cx.defer_in(window, move |view, window, cx| {
                    let state = |view: &Proofread| {
                        let drafted = view
                            .review
                            .findings
                            .draft()
                            .map(|draft| {
                                draft
                                    .findings()
                                    .iter()
                                    .map(|finding| {
                                        (
                                            finding.id().as_str().to_owned(),
                                            finding.text().to_owned(),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let notice = view.review.findings.notice().map(str::to_owned);
                        let marked = view.review.coverage.mark_of(&b_file).map(|mark| {
                            matches!(
                                mark,
                                proofread_ui_reader::coverage::FileMark::Reviewed { .. }
                            )
                        });
                        (drafted, notice, marked)
                    };
                    let (b_findings, notice, b_marked) = state(view);
                    let held_before_input = Turn {
                        findings_stale: view.findings_are_stale(cx),
                        coverage_stale: view.coverage_is_stale(cx),
                        discussion_stale: view.discussion_is_stale(cx),
                        scope: view.review.findings.scope().map(|scope| scope.key.clone()),
                        b_findings,
                        notice,
                        b_marked,
                        b_findings_after: Vec::new(),
                        notice_after: None,
                        b_marked_after: None,
                        composer_after: false,
                        b_composer_open: false,
                        b_composer_survived: false,
                        b_findings_after_composer: Vec::new(),
                        b_composer_closed: false,
                        b_reply_after: None,
                        b_reply_settled: false,
                    };
                    // A's controls, reached after the switch: every name they
                    // carry is one B has too. None may act on B.
                    let from_a = |event: DetailEvent| DetailAsk {
                        review: Some(a_key_drawn.clone()),
                        event,
                    };
                    let line = LinePick {
                        path: a_path_drawn.clone(),
                        side: Side::Modified,
                        line: b_line,
                    };
                    view.on_detail_event(
                        &from_a(DetailEvent::Remove(a_id_drawn.clone())),
                        window,
                        cx,
                    );
                    view.on_detail_event(
                        &from_a(DetailEvent::Edit(a_id_drawn.clone())),
                        window,
                        cx,
                    );
                    view.on_detail_event(
                        &from_a(DetailEvent::RunAction(
                            a_id_drawn.clone(),
                            "explain".to_owned(),
                        )),
                        window,
                        cx,
                    );
                    view.on_detail_event(
                        &from_a(DetailEvent::WriteOnLine(Some(line.clone()))),
                        window,
                        cx,
                    );
                    view.on_detail_event(
                        &from_a(DetailEvent::ChooseReviewed {
                            path: a_path_drawn.clone(),
                            reviewed: true,
                        }),
                        window,
                        cx,
                    );
                    let (b_findings_after, notice_after, b_marked_after) = state(view);
                    let composer_after = view.composer_open();
                    // An input drawn for the review now shown still opens where
                    // it says: there is a line of B's at that path.
                    view.on_detail_event(
                        &DetailAsk {
                            review: Some(b_key.clone()),
                            event: DetailEvent::WriteOnLine(Some(line)),
                        },
                        window,
                        cx,
                    );
                    let b_composer_open = view.composer_open();
                    // The composer the region holds is B's: A's Save, Discard,
                    // Close and scope controls reached now must leave B's words
                    // and B's draft alone.
                    view.on_detail_event(&from_a(DetailEvent::ComposerSave), window, cx);
                    view.on_detail_event(&from_a(DetailEvent::ComposerDiscard), window, cx);
                    view.on_detail_event(&from_a(DetailEvent::ComposerClose), window, cx);
                    view.on_detail_event(
                        &from_a(DetailEvent::ComposerScope(
                            proofread_ui_reader::composer::Scope::Change,
                        )),
                        window,
                        cx,
                    );
                    let b_composer_survived = view.composer_open();
                    let b_findings_after_composer = drafted(view);
                    // B's own control still acts: its discard closes what it
                    // drew.
                    view.on_detail_event(
                        &DetailAsk {
                            review: Some(b_key.clone()),
                            event: DetailEvent::ComposerDiscard,
                        },
                        window,
                        cx,
                    );
                    let b_composer_closed = !view.composer_open();
                    // The thread A's card names is one B has too, with a reply
                    // of B's in it. A's reply controls, reached now, must not
                    // settle, post or close B's reply.
                    let thread = proofread_review_discussion::ThreadId::new("github", "1001");
                    view.review
                        .discussion
                        .replies
                        .set(&thread, "B's unsent reply");
                    view.on_detail_event(
                        &from_a(DetailEvent::SettleReply(
                            thread.clone(),
                            proofread_ui_discussion::discussion::ReplySettle::Discard,
                        )),
                        window,
                        cx,
                    );
                    view.on_detail_event(&from_a(DetailEvent::ReplyPost), window, cx);
                    view.on_detail_event(&from_a(DetailEvent::ReplyClose), window, cx);
                    let b_reply_after = view
                        .review
                        .discussion
                        .replies
                        .get(&thread)
                        .map(str::to_owned);
                    // B's own control of the same thread is answered: the
                    // region's own guard, not luck, refused A's.
                    view.on_detail_event(
                        &DetailAsk {
                            review: Some(b_key.clone()),
                            event: DetailEvent::SettleReply(
                                thread.clone(),
                                proofread_ui_discussion::discussion::ReplySettle::Discard,
                            ),
                        },
                        window,
                        cx,
                    );
                    let b_reply_settled = view.review.discussion.replies.get(&thread).is_none();
                    *slot.borrow_mut() = Some(Turn {
                        b_findings_after,
                        notice_after,
                        b_marked_after,
                        composer_after,
                        b_composer_open,
                        b_composer_survived,
                        b_findings_after_composer,
                        b_composer_closed,
                        b_reply_after,
                        b_reply_settled,
                        ..held_before_input
                    });
                });
            });
        })
        .expect("the Proofread window");
        let turn = turn.borrow_mut().take().expect("the deferred action ran");
        assert!(
            !turn.findings_stale,
            "the findings are already the new review's"
        );
        assert!(
            !turn.coverage_stale,
            "the coverage is already the new review's"
        );
        assert!(
            !turn.discussion_stale,
            "the threads are already the new review's"
        );
        let repository = cx.update(|cx| {
            view.read(cx)
                .local
                .read(cx)
                .summary()
                .expect("the repository is open")
                .id()
                .as_str()
                .to_owned()
        });
        let expected = proofread_review_id::branch_draft_key(
            &repository,
            "refs/heads/main",
            "refs/heads/other",
        );
        assert_eq!(
            turn.scope,
            Some(expected),
            "the reader already holds the new review's draft"
        );
        assert_ne!(
            turn.scope,
            Some(a_key.clone()),
            "the reader's draft moved off the review that was left"
        );
        assert_eq!(
            turn.b_findings,
            vec![(b_id.as_str().to_owned(), "B's private note".to_owned())],
            "the new review's draft is its own, with a finding of the name A's has"
        );
        assert_eq!(turn.notice, None);
        assert_eq!(
            turn.b_marked,
            Some(false),
            "B's file is not marked Reviewed"
        );

        // A's controls changed nothing of B: not its finding, not the notice a
        // command of A's would have said, not its file's mark, and no editor
        // opened on the words B wrote.
        assert_eq!(
            turn.b_findings_after, turn.b_findings,
            "A's stale controls left B's draft as it was"
        );
        assert_eq!(turn.notice_after, None, "B says nothing A asked for");
        assert_eq!(
            turn.b_marked_after,
            Some(false),
            "A's stale mark did not mark B's file"
        );
        assert!(
            !turn.composer_after,
            "no editor of B's opened for a control drawn for A"
        );
        assert!(
            turn.b_composer_open,
            "an input drawn for the review now shown still writes where it says"
        );
        assert!(
            turn.b_composer_survived,
            "A's stale composer controls left B's editor open"
        );
        assert_eq!(
            turn.b_findings_after_composer, turn.b_findings,
            "A's stale Save wrote nothing into B's draft"
        );
        assert!(
            turn.b_composer_closed,
            "B's own discard closed its editor, so it was B's editor the guard kept"
        );
        assert_eq!(
            turn.b_reply_after.as_deref(),
            Some("B's unsent reply"),
            "A's stale reply controls left B's reply to the thread of the same id"
        );
        assert!(
            turn.b_reply_settled,
            "B's own settle of the same thread was answered"
        );
        assert_eq!(
            shown(cx, &view),
            Some(other.comparison_id()),
            "the other branch's comparison is what the reader shows"
        );

        // And A's finding is where the reviewer left it.
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());
        assert_eq!(
            cx.update(|cx| drafted(view.read(cx))),
            vec![(a_id.as_str().to_owned(), "A's private note".to_owned())],
            "the action before the frame left A's draft as it was"
        );
    }

    /// A saved review opened from its row hands the reader its own draft as it
    /// is attached: the finding the reviewer left is in the region, the review
    /// that was left has none, and no composer of either is drawn. The marks
    /// kept for it follow as the comparison arrives, without a frame in
    /// between.
    #[gpui_kit::test]
    fn opening_a_saved_review_hands_the_reader_its_draft_before_a_read_answers(
        cx: &mut TestAppContext,
    ) {
        use proofread_review::{ComparisonContext, FindingTarget};

        let repository = Repository::new();
        let (handle, view) = open_window_with_state(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());

        // The review the reviewer leaves: one finding on its first file, which
        // is then marked reviewed, both kept on this device.
        let (a_key, a_file, a_id) = view.update(cx, |view, cx| {
            let scope = view.shown_scope(cx).expect("the branch is a review");
            let comparison = view
                .detail
                .read(cx)
                .comparison()
                .expect("the branch is shown")
                .clone();
            let file = comparison.files()[0].id().clone();
            let context = ComparisonContext::new(
                &comparison,
                scope.base_revision.clone(),
                scope.head_revision.clone(),
            );
            let id = view
                .review
                .findings
                .add(
                    "A's private note",
                    context,
                    FindingTarget::file(&comparison, &file).expect("a file of the comparison"),
                )
                .expect("a finding in A's draft");
            view.mark_reviewed_and_next(cx);
            view.keep_review_record(cx);
            (scope.key.clone(), file, id)
        });

        // Another review of the same target, with a finding of its own, so the
        // draft handed over can be told from the one left behind.
        let other = repository.request("main", "other");
        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        let b_file = view.update(cx, |view, cx| {
            let scope = view.shown_scope(cx).expect("the other branch is a review");
            let comparison = view
                .detail
                .read(cx)
                .comparison()
                .expect("the other branch is shown")
                .clone();
            let file = comparison
                .files()
                .iter()
                .find(|file| file.path() == "other.txt")
                .expect("the other branch adds other.txt")
                .id()
                .clone();
            let context = ComparisonContext::new(
                &comparison,
                scope.base_revision.clone(),
                scope.head_revision.clone(),
            );
            view.review
                .findings
                .add(
                    "B's private note",
                    context,
                    FindingTarget::file(&comparison, &file).expect("a file of the comparison"),
                )
                .expect("a finding in B's draft");
            view.keep_review_record(cx);
            file
        });
        assert_ne!(a_file, b_file, "the two reviews have their own files");

        // The saved review's read is held, so what the reader holds when the
        // row is chosen is the attach alone, not a completion.
        hold(cx, &view, 1);
        struct Attached {
            a_cards: Vec<proofread_review::FindingId>,
            b_cards: Vec<proofread_review::FindingId>,
            draft: Option<proofread_review_id::ReviewKey>,
            coverage: Option<proofread_review_id::ReviewKey>,
            composer: bool,
        }
        let attached: Rc<std::cell::RefCell<Option<Attached>>> =
            Rc::new(std::cell::RefCell::new(None));
        let slot = attached.clone();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.switch_review(&a_key, window, cx);
                let detail = view.detail.read(cx);
                *slot.borrow_mut() = Some(Attached {
                    a_cards: detail.finding_ids_in_file(&a_file),
                    b_cards: detail.finding_ids_in_file(&b_file),
                    draft: view.review.findings.scope().map(|scope| scope.key.clone()),
                    coverage: view.review.coverage.scope().map(|scope| scope.key.clone()),
                    composer: view.composer_open(),
                });
            });
        })
        .expect("the Proofread window");
        let attached = attached.borrow_mut().take().expect("the row was chosen");
        assert_eq!(
            attached.a_cards,
            vec![a_id.clone()],
            "the reader holds A's finding as the review is attached"
        );
        assert!(
            attached.b_cards.is_empty(),
            "the review that was left handed nothing over: {:?}",
            attached.b_cards
        );
        assert_eq!(attached.draft, Some(a_key.clone()));
        assert_eq!(
            attached.coverage,
            Some(a_key.clone()),
            "coverage follows the review being brought back"
        );
        assert!(!attached.composer, "no editor of either review is drawn");

        // The pinned read answers, and the mark kept for A is on the reader in
        // that turn, before another frame draws.
        cx.run_until_parked();
        assert_eq!(held(cx, &view), 1, "the saved review's read is held");
        let mark: Rc<std::cell::RefCell<Option<_>>> = Rc::new(std::cell::RefCell::new(None));
        let written = mark.clone();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.local
                    .update(cx, |local, cx| local.deliver_held_branch_completion(0, cx));
                // The emit is an effect: this callback is queued behind it, so
                // it sees what the completion handed the reader before the next
                // frame draws.
                cx.defer_in(window, move |view, _, cx| {
                    *written.borrow_mut() = view.detail.read(cx).file_mark(&a_file).cloned();
                });
            });
        })
        .expect("the Proofread window");
        let mark = mark.borrow_mut().take();
        assert!(
            matches!(
                mark,
                Some(proofread_ui_reader::coverage::FileMark::Reviewed { .. })
            ),
            "the mark kept for the review is handed over as it arrives: {mark:?}"
        );
    }
}
