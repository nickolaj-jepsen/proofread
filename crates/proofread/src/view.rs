use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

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
use proofread_coverage::ChangeIdentity;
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
use crate::preferences::AppPreferences;
use crate::review_source::{self, ActiveSource};
use crate::state::StateStore;
use crate::tools;
use proofread_repository_session::KnownRepository;
use proofread_ui_reader::detail::{ChangeTotals, DetailPosition, ReadingChoices, ReviewDetail};
use proofread_ui_reader::files;
use proofread_ui_repositories::history;
use proofread_ui_repositories::history::ReviewSection;
use proofread_ui_text::selectable;
use proofread_workspace_store::{SavedRepository, SavedWorkspace, SavedWorktree};

mod accounts;
mod analyzers;
mod code;
mod code_ground;
mod code_places;
mod column;
mod commands;
mod commit_page;
mod commits;
mod composer;
mod coverage;
mod discussion;
mod editor;
mod file_counts;
mod file_filters;
mod file_views;
mod finding_actions;
mod findings;
mod findings_tab;
mod finish;
mod finish_handoff;
mod finish_handoff_window;
mod finish_history;
mod finish_panel;
mod history_search;
mod loading;
mod main_button;
mod narrow;
mod notices;
mod open_remote;
mod open_repository;
mod open_review;
mod path;
mod plugin_runs;
mod plugin_switch;
mod preferences;
mod pull_request;
mod range;
mod reader_plugins;
mod reading;
mod remote_sides;
mod resume;
pub(crate) mod review_commits;
mod review_header;
mod review_menu;
mod review_since;
mod revision_read;
mod revisions;
mod runs;
mod settings;
mod settings_accounts;
mod settings_code;
mod settings_declared;
mod settings_editor;
mod settings_files;
mod settings_generated;
mod settings_keyboard;
mod settings_managed;
mod settings_notifications;
mod settings_pages;
mod settings_plugins;
mod settings_secrets;
mod sidebar;
mod switcher;
mod uncommitted;
mod uses_tab;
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
pub(crate) use commands::{
    open_palette_in_active_window, open_settings_in_active_window, zoom_active_window,
};
use discussion::DiscussionState;
use open_review::OpenReview;
use proofread_ui_reader::{DETAIL_KEY_CONTEXT, WORKSPACE_KEY_CONTEXT};
use sidebar::SidebarState;
use switcher::ReviewsState;

/// The workspace file counts a pane's width in lengths of this many pixels at
/// normal zoom, whatever the interface's base size has become since.
const FILE_WIDTH_UNIT: f32 = 12.;

fn width_from_file(width: f32) -> f32 {
    width * proofread_theme::at_base(FILE_WIDTH_UNIT).0
}

fn width_for_file(width_rem: f32) -> f32 {
    width_rem / proofread_theme::at_base(FILE_WIDTH_UNIT).0
}

const NO_REPOSITORY: &str = "No repository";

const SAMPLE_ACTION: &str = "Open sample review";

const STATE_UNAVAILABLE_NOTICE: &str = "Your drafts, coverage and account will not be kept: \
this computer names no per-user folder for them";

const SAMPLE_NOTICE: &str = "Sample data";

const EXTENSION_NOTICE: &str = "Extension data";

const OPEN_REPOSITORY_ACTION: &str = "Open repository…";

const COMPARE_NEEDS_REPOSITORY: &str =
    "Compare branches needs a repository. Open one here, then choose Compare branches… again.";

const HISTORY_PANE_TITLE: &str = "Commits";
const HISTORY_EMPTY_TITLE: &str = "No commits yet";
const HISTORY_EMPTY_DESCRIPTION: &str =
    "Open the sample review to explore the workspace with sample commits.";
const HISTORY_NO_SOURCE_DESCRIPTION: &str = "Open a repository (Ctrl+O) to review your own changes, or compare two of its branches. The sample review is a way to look around first.";

const DETAIL_PANE_TITLE: &str = "Details";
const DETAIL_EMPTY_TITLE: &str = "No commit selected";
const DETAIL_EMPTY_DESCRIPTION: &str =
    "Select a commit in Commits to review its message and changes.";

struct LocalOutcome {
    commit: ComparisonId,
    base: ComparisonBase,
    shown: bool,
}

#[derive(Clone)]
struct FollowTarget {
    commit: ComparisonId,
    path: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    Repository,
    Worktree,
    Ref,
    Checkout,
    BranchTarget,
    BranchFeature,
    File,
    Filter,
    Commands,
    FindingAction,
    PullRequest,
    Reviews,
}

impl PickerKind {
    /// Both are the one list the path opens, each with its own rows first.
    fn lists_places(self) -> bool {
        matches!(self, Self::Repository | Self::Reviews)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Repository | Self::Reviews => "Switch review or repository",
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
        }
    }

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
            Self::Repository | Self::Reviews => {
                "Search reviews, branches and repositories, or type a path"
            }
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
        }
    }
}

type ChooseRow = Rc<dyn Fn(usize, &mut Window, &mut App)>;

struct Picker {
    kind: PickerKind,
    command: Entity<CommandState>,
    reason: Option<&'static str>,
    problem: Option<String>,
    nearby: Option<(proofread_git::Nearby, String)>,
}

struct PickerRow {
    id: String,
    label: String,
    selected: bool,
    hint: Option<String>,
    group: Option<&'static str>,
    badge: Option<Badge>,
    choice: PickerChoice,
}

#[derive(Clone)]
struct Badge {
    words: String,
    loud: bool,
}

#[derive(Clone)]
enum PickerChoice {
    Repository(RepositoryLocation),
    Browse,
    Remote,
    Nearby {
        path: std::path::PathBuf,
        typed: String,
    },
    Worktree {
        path: std::path::PathBuf,
        name: String,
    },
    /// Inspect this ref's history; `None` returns to the default history.
    Ref(Option<proofread_git::RefTip>),
    Checkout(proofread_git::RefTip),
    BranchTarget(proofread_git::RefTip),
    BranchFeature(proofread_git::RefTip),
    File {
        id: FileId,
        search: String,
    },
    /// List only the files a plugin's filter keeps (`Some`), or every file.
    Filter(Option<String>),
    Command(commands::CommandChoice),
    Review(ReviewKey),
    WaitingPullRequest(String),
    ReviewBranch(proofread_git::RefTip),
    Run(&'static str),
    ConnectAccount(String),
    FindingAction {
        finding: proofread_review::FindingId,
        key: String,
    },
}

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

/// The files of `current` whose content `shown` does not hold yet, when that is
/// all that differs. A side with no identity of its own is identified by its
/// content, so what was read of the file before does not stand for it now.
fn files_filled<'a>(
    shown: &Comparison,
    current: &'a Comparison,
) -> Option<Vec<&'a proofread_review::ChangedFile>> {
    let same = shown.id() == current.id()
        && shown.original() == current.original()
        && shown.modified() == current.modified()
        && shown.files_note() == current.files_note()
        && shown.files().len() == current.files().len();
    if !same {
        return None;
    }
    shown
        .files()
        .iter()
        .zip(current.files())
        .filter(|(before, now)| before != now)
        .map(|(before, now)| {
            (before.id() == now.id() && ChangeIdentity::of(before) == ChangeIdentity::of(now))
                .then_some(now)
        })
        .collect()
}

pub struct Proofread {
    split: Entity<ResizableState>,
    split_viewport_width: Pixels,
    _bounds_subscription: Subscription,
    root_focus: FocusHandle,
    focus_outside_seen: bool,
    sidebar: SidebarState,
    waiting: waiting::WaitingState,
    telling: notices::Telling,
    history_focus: FocusHandle,
    detail_focus: FocusHandle,
    review: OpenReview,
    detail: Entity<ReviewDetail>,
    _reply_observer: Subscription,
    _submit_observer: Subscription,
    _filter_observer: Subscription,
    _action_observer: Subscription,
    _account_observer: Subscription,
    _handoff_observer: Subscription,
    _analyzer_observer: Subscription,
    _detail_subscription: Subscription,
    _detail_observer: Subscription,
    sample: Option<SampleReview>,
    active: Option<ActiveSource>,
    visit: u64,
    selected: Option<ComparisonId>,
    extensions: Entity<ExtensionHost>,
    plugin_slot: Entity<PluginSlot>,
    _extensions_subscription: Subscription,
    groups_focus: FocusHandle,
    local: Entity<LocalGit>,
    picker: Option<Picker>,
    opening_repository: Option<open_repository::OpeningRepository>,
    remote: Option<open_remote::RemoteForm>,
    settings: Option<settings::SettingsModal>,
    errand: Option<accounts::AccountErrand>,
    /// What finished behind the settings and waits for them to close.
    held: std::collections::VecDeque<settings::Held>,
    history_scroll: VirtualListScrollHandle,
    history_sizes: RefCell<Rc<Vec<Size<Pixels>>>>,
    files_scroll: VirtualListScrollHandle,
    name_filter: NameFilter,
    file_counts: file_counts::FileCounts,
    files_revealed: std::cell::Cell<Option<usize>>,
    closed_folders: std::collections::HashSet<String>,
    /// The list column shows the commit's files in place of the commits.
    commit_files_open: bool,
    main_shown: main_button::Shown,
    /// Inspection is an intent, not an inference: a clone whose `origin/main`
    /// and `main` name one commit would otherwise look like an inspected remote
    /// ref the moment the repository opened.
    inspected_ref: Option<RefTip>,
    revealed_ref: Option<RefTip>,
    holding: Vec<review_menu::HoldingRead>,
    pull_answers: HashMap<(String, String, String), review_menu::PullLook>,
    pull_ahead: HashMap<review_menu::PullAheadKey, review_menu::PullAhead>,
    range_anchor: Option<ComparisonId>,
    range_diff: Option<BranchRequest>,
    since: review_since::SinceReads,
    row_menu_focus: FocusHandle,
    open_menu: Option<review_menu::OpenMenu>,
    menu_generation: u64,
    pending_ref_tip: Option<RefTip>,
    sidebar_reveal: Option<String>,
    reveal_pulse: Option<ComparisonId>,
    pulse_generation: u64,
    pending_head_reveal: bool,
    history_notice: Option<String>,
    eye_note: Option<(String, String)>,
    local_description: Option<CommitDescription>,
    uncommitted: Option<uncommitted::UncommittedView>,
    keeping_uncommitted: Option<Task<()>>,
    copies_in_use: uncommitted::CopiesInUse,
    follow: Option<FollowScope>,
    follow_request: u64,
    follow_task: Option<Task<()>>,
    follow_scroll: VirtualListScrollHandle,
    pending_follow: Option<FollowTarget>,
    follow_landing: Option<FollowTarget>,
    history_search: history_search::SearchField,
    search: Option<crate::search::SearchScope>,
    search_request: u64,
    search_task: Option<Task<()>>,
    search_scroll: VirtualListScrollHandle,
    /// A commit found that the history is being read down to, and whether the
    /// list scrolls to it once it is there.
    pending_search: Option<(ComparisonId, bool)>,
    /// The commits found are listed on their own, without the graph.
    search_only: bool,
    /// The commits the search was asked of.
    search_place: Option<history_search::SearchPlace>,
    local_outcome: Option<LocalOutcome>,
    remote_sides: remote_sides::RemoteSides,
    file_views: file_views::Views,
    observed_repository: Option<String>,
    _local_subscription: Subscription,
    /// The zoom last seen, to tell a zoom from a change between light and dark.
    zoom: u16,
    _zoom_observer: Subscription,
    state_store: Option<StateStore>,
    state_unavailable: bool,
    /// It is the reviewer's decision, not this window's: a restored width that
    /// had to be clamped to a smaller window leaves it alone, so the next run in
    /// a comfortable window brings the chosen proportion back.
    saved_history_width_rem: Option<f32>,
    history_width_rem: f32,
    committed_context: Option<String>,
    restored_active: Option<(RepositoryLocation, SavedWorktree)>,
    pending_state: Option<SavedWorkspace>,
    /// The one writer: writes are serialized so an older snapshot can never
    /// replace a newer one on disk.
    state_write: Option<Task<()>>,
    close_guard: Option<CloseGuard>,
    keep_forge_through_restore: bool,
    reviews: ReviewsState,
    revision_ticks: u32,
    _revision_clock: Task<()>,
    _activation: Subscription,
    preferences: Entity<AppPreferences>,
    _preferences_observer: Subscription,
    editor: editor::EditorState,
    code: code::CodeState,
}

impl Proofread {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_sources(ExtensionSources::from_environment(), window, cx)
    }

    pub(crate) fn with_sources(
        sources: ExtensionSources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let remote_hosts = std::sync::Arc::new(proofread_remote_client::RemoteHosts::new(
            crate::ssh_connector(),
        ));
        let preferences = AppPreferences::open(None, cx);
        Self::with_sources_and_state(sources, None, preferences, None, remote_hosts, window, cx)
    }

    pub(crate) fn with_sources_and_state(
        sources: ExtensionSources,
        state: Option<StateStore>,
        preferences: Entity<AppPreferences>,
        start: Option<crate::host::RepositoryLocation>,
        remote_hosts: std::sync::Arc<proofread_remote_client::RemoteHosts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root_focus = cx.focus_handle();
        commands::register_view(window, cx);
        let sidebar_focus = cx.focus_handle().tab_stop(true);
        let history_focus = cx.focus_handle().tab_stop(true);
        let detail_focus = cx.focus_handle().tab_stop(true);
        let groups_focus = cx.focus_handle().tab_stop(true);
        history_focus.focus(window, cx);
        let approvals = crate::code_approvals::open(sources.data_home(), cx);
        let extensions = cx.new(|cx| ExtensionHost::new(sources, cx));
        let source = preferences::setting_source(&preferences);
        let declared = preferences.read(cx).layers().declared_plugins().clone();
        extensions.update(cx, |host, cx| {
            host.begin_with_declared(declared);
            host.set_setting_source(source);
            host.refresh_settings(cx);
        });
        let is_on = {
            let preferences = preferences.read(cx);
            let off: Vec<String> = extensions
                .read(cx)
                .entries()
                .iter()
                .map(|entry| entry.id().to_owned())
                .filter(|id| !preferences.get(&proofread_preferences::plugin_on(id)))
                .collect();
            move |id: &str| !off.iter().any(|off| off == id)
        };
        extensions.update(cx, |host, cx| host.start(is_on, window, cx));
        let plugin_slot = {
            let command = |run: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| {
                let this = cx.entity().downgrade();
                Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| run(this, id, window, cx)).ok();
                })
            };
            let turn_off = command(|this, id, window, cx| {
                this.ask_about_plugin(id, plugin_switch::PluginAsk::TurnOff, window, cx);
            });
            let open = command(|this, id, window, cx| {
                this.open_settings(Some(settings_plugins::plugin_setting(id)), window, cx);
            });
            cx.new(|cx| PluginSlot::new(extensions.clone(), turn_off, open, cx))
        };
        let tools = std::sync::Arc::new(tools::comparison_tools());
        let detail = {
            let tools = std::sync::Arc::clone(&tools);
            cx.new(|cx| ReviewDetail::new(tools, cx))
        };
        reader_plugins::push_reader_plugin_inputs(&detail, &extensions, Default::default(), cx);
        let detail_subscription = cx.subscribe_in(&detail, window, |this, _, event, window, cx| {
            this.on_detail_event(event, window, cx);
        });
        let detail_observer = cx.observe_in(&detail, window, |this, _, window, cx| {
            this.follow_code(window, cx);
            this.note_review(cx);
            this.advance_file_filter(cx);
            this.read_shown_forge_file(cx);
            this.read_shown_remote_sides(cx);
            this.sync_file_views(cx);
            this.look_for_file(false, cx);
            if this.follow_control(cx) != this.detail.read(cx).follow() {
                cx.notify();
            }
        });
        let local = cx.new(|cx| LocalGit::with_remote_hosts(tools, remote_hosts, cx));
        let closing_local = local.downgrade();
        let state_owner = cx.entity().downgrade();
        let settings_owner = cx.entity().downgrade();
        let saved_preferences = preferences.downgrade();
        let saved_approvals = extensions.downgrade();
        let saved_code_approvals = approvals.downgrade();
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
                // Before the next one, which waits for what this begins to save.
                Box::new(move |cx: &mut App| {
                    settings_owner
                        .update(cx, |view, cx| view.keep_typed_settings(cx))
                        .ok();
                    false
                }),
                Box::new(move |cx: &mut App| {
                    saved_preferences
                        .upgrade()
                        .is_some_and(|preferences| preferences.read(cx).layers().is_saving())
                }),
                Box::new(move |cx: &mut App| {
                    saved_approvals
                        .upgrade()
                        .is_some_and(|host| host.read(cx).is_saving_approvals())
                }),
                Box::new(move |cx: &mut App| {
                    saved_code_approvals
                        .upgrade()
                        .is_some_and(|approvals| approvals.read(cx).is_saving())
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
        let subscription = cx.observe(&extensions, |this, _, cx| {
            this.follow_plugin_settings(cx);
            this.push_reader_plugin_inputs(cx);
            this.sync_file_views(cx);
            this.detail.update(cx, |_, cx| cx.notify());
            this.review.group_problem = None;
            this.set_aside_review_without_provider(cx);
            let _ = this.advance_forge_resume(cx);
            this.show_opened_review(cx);
            this.show_forge_file_content(cx);
            this.advance_forge_revisions(cx);
            this.advance_forge_update(cx);
            this.sync_discussion(cx);
            this.sync_waiting(cx);
            this.follow_requests(cx);
            this.note_review(cx);
            this.sync_review_groups(cx);
            this.stop_unused_plugins(cx);
            this.refresh_plugin_question(cx);
            if !this.extensions.read(cx).is_saving_approvals() {
                this.complete_deferred_close(cx);
            }
            cx.notify();
        });
        let account_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.follow_account(window, cx);
        });
        let reply_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.take_answer(window, cx, Self::advance_reply);
        });
        let submit_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.take_answer(window, cx, Self::advance_submission);
        });
        let handoff_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.advance_handoff(window, cx);
        });
        let action_observer = cx.observe_in(&extensions, window, |this, _, window, cx| {
            this.take_answer(window, cx, Self::advance_finding_action);
        });
        let filter_observer = cx.observe(&extensions, |this, _, cx| {
            this.advance_file_filter(cx);
        });
        let analyzer_observer = cx.observe(&extensions, |this, _, cx| {
            this.advance_analyses(cx);
        });
        let history_search = history_search::SearchField::new(&local, window, cx);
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
            // not keep that temporary clamp.
            if !this.split.read(cx).is_resizing() {
                this.split = cx.new(|_| ResizableState::default());
                cx.notify();
            }
        });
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
            this.follow_window_activation(window.is_window_active(), cx);
            if window.is_window_active() {
                this.check_unasked(cx);
                this.refresh_waiting(cx);
                this.look_for_file(true, cx);
                this.local
                    .update(cx, |local, cx| local.count_uncommitted(cx));
                this.preferences.update(cx, AppPreferences::reload);
                this.code.reload_approvals(cx);
                this.extensions.update(cx, ExtensionHost::read_secret_files);
            }
        });
        let preferences_observer = cx.observe_in(&preferences, window, |this, _, window, cx| {
            this.follow_declared_plugins(cx);
            this.apply_preferences(window, cx);
            this.take_answer(window, cx, Self::ask_again_with_other_programs);
            this.follow_plugin_switches(window, cx);
            this.complete_deferred_close(cx);
        });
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
            _account_observer: account_observer,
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
            local,
            picker: None,
            opening_repository: None,
            remote: None,
            settings: None,
            errand: None,
            held: std::collections::VecDeque::new(),
            sidebar: SidebarState::new(sidebar_focus, cx.focus_handle()),
            waiting: waiting::WaitingState::default(),
            telling: notices::Telling::new(window, cx),
            history_scroll: VirtualListScrollHandle::new(),
            history_sizes: RefCell::default(),
            files_scroll: VirtualListScrollHandle::new(),
            name_filter: NameFilter::new(window, cx),
            file_counts: file_counts::FileCounts::default(),
            files_revealed: std::cell::Cell::new(None),
            closed_folders: std::collections::HashSet::new(),
            commit_files_open: false,
            main_shown: main_button::Shown::default(),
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
            copies_in_use: Default::default(),
            local_outcome: None,
            remote_sides: remote_sides::RemoteSides::default(),
            file_views: file_views::Views::default(),
            observed_repository: None,
            follow: None,
            follow_request: 0,
            follow_task: None,
            follow_scroll: VirtualListScrollHandle::new(),
            pending_follow: None,
            history_search,
            search: None,
            search_request: 0,
            search_task: None,
            search_scroll: VirtualListScrollHandle::new(),
            pending_search: None,
            search_only: false,
            search_place: None,
            follow_landing: None,
            _local_subscription: local_subscription,
            zoom: proofread_theme::zoom(cx),
            _zoom_observer: cx.observe_global::<gpui_kit::component::Theme>(Self::note_zoom),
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
            preferences,
            _preferences_observer: preferences_observer,
            editor: editor::EditorState::default(),
            code: code::CodeState::new(approvals, cx),
        };
        this.follow_window_activation(window.is_window_active(), cx);
        this.apply_preferences(window, cx);
        this.begin_to_follow_plugin_switches(cx);
        // Applied before the first frame, so a saved width can never arrive late
        // and overwrite a layout the reviewer has already chosen here.
        this.resume(state, start.is_none(), cx);
        if let Some(start) = start {
            this.open_location_at(start, open_repository::OpenOrigin::Chosen, window, cx);
        }
        this
    }

    pub(crate) fn mark_state_unavailable(&mut self, cx: &mut Context<Self>) {
        self.state_unavailable = true;
        cx.notify();
    }

    fn resume(&mut self, state: Option<StateStore>, reopen: bool, cx: &mut Context<Self>) {
        let Some(store) = state else {
            return;
        };
        let saved = store.load();
        let journal = self.review.findings.ledger().journal().clone();
        journal.set_store(Some(crate::publications::beside(&store)));
        self.review.findings =
            Findings::with_store(Some(crate::review_files::drafts(&store)), journal);
        self.review.discussion =
            DiscussionState::with_store(Some(crate::review_files::drafts(&store)));
        self.review.coverage = Coverage::with_store(
            Some(CoverageStore::beside(&store)),
            self.review.coverage.mode(),
        );
        self.open_review_records(&store);
        self.state_store = Some(store);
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
            self.history_width_rem = width_from_file(width);
        }
        self.sidebar.collapsed = saved.sidebar_collapsed();
        if let Some(width) = saved.sidebar_width_rem() {
            self.sidebar.saved_width_rem = Some(width);
            self.sidebar.width_rem = width_from_file(width);
        }
        self.detail.update(cx, |detail, cx| {
            detail.restore_reading_choices(
                ReadingChoices {
                    single_file: saved.single_file(),
                    split: saved.split(),
                    hide_whitespace: saved.whitespace_hidden(),
                },
                cx,
            )
        });
        if !reopen {
            return;
        }
        self.sidebar.review_open = saved.review().is_some();
        let active = saved.active_worktree().and_then(|worktree| {
            RepositoryLocation::saved(
                saved.active_repository().unwrap_or_default(),
                saved.active_host(),
                worktree,
            )
        });
        if let Some(review) = saved.review().cloned() {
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
            self.committed_context = saved
                .active_repository()
                .map(|repository| format!("{repository}|{}", location.path().display()));
            self.local
                .update(cx, |local, cx| local.open_location(location, cx));
        }
    }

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

    fn commit_pane_width(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) {
        let rem = window.rem_size().as_f32();
        if rem <= 0. {
            return;
        }
        let width_rem = width.as_f32() / rem;
        if !width_rem.is_finite() || width_rem <= 0. {
            return;
        }
        self.saved_history_width_rem = Some(width_for_file(width_rem));
        self.history_width_rem = width_rem;
        self.persist_workspace(cx);
    }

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

    fn note_zoom(&mut self, cx: &mut Context<Self>) {
        let zoom = proofread_theme::zoom(cx);
        if std::mem::replace(&mut self.zoom, zoom) != zoom {
            // The Kit keeps the panes' measured pixels, which were the last
            // zoom's: the panes are laid out again from their own widths.
            self.split = cx.new(|_| ResizableState::default());
            cx.notify();
        }
    }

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

    fn persist_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.state_store.clone() else {
            return;
        };
        self.pending_state = Some(self.workspace_state(cx));
        if self.state_write.is_none() {
            self.start_write(store, cx);
        }
    }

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
            // is dropped.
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
            .with_whitespace_hidden(self.detail.read(cx).reading_choices().hide_whitespace)
            .with_review(self.review.committed_review.clone())
    }

    pub(crate) fn state_flushed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_state.is_some()
            && self.state_write.is_none()
            && let Some(store) = self.state_store.clone()
        {
            self.start_write(store, cx);
        }
        self.pending_state.is_none() && self.state_write.is_none() && self.reviews.are_written()
    }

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

    /// A write that failed is not a review problem: the previous state is still
    /// intact and readable, and the next committed change tries again.
    fn finish_write(&mut self, _outcome: std::io::Result<()>, cx: &mut Context<Self>) {
        self.state_write = None;
        if self.pending_state.is_some()
            && let Some(store) = self.state_store.clone()
        {
            self.start_write(store, cx);
            return;
        }
        self.complete_deferred_close(cx);
    }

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

    pub fn preferences(&self) -> &Entity<AppPreferences> {
        &self.preferences
    }

    pub fn extensions(&self) -> &Entity<ExtensionHost> {
        &self.extensions
    }

    fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = {
            let review = self.sample.get_or_insert_with(SampleReview::new);
            review
                .commits()
                .first()
                .map(|commit| commit.comparison().id().clone())
        };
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

    fn select_sample_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Sample) {
            return;
        }
        self.open_sample(window, cx);
    }

    fn select_repository_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Local) {
            return;
        }
        self.enter_source(ActiveSource::Local, Some(window), cx);
        self.select_first_local(cx);
    }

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

    fn select_first_local(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_none()
            && let Some(first) = self.comparison_order(cx).into_iter().next()
        {
            self.select_comparison(first, cx);
        }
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
            if !self.accept_resumed_review(cx) {
                return;
            }
            self.select_comparison(first, cx);
            self.finish_forge_resume(cx);
            self.note_review(cx);
        }
    }

    fn read_shown_forge_file(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) {
            return;
        }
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
        self.push_reader_plugin_inputs(cx);
    }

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
        // A large pull request's files arrive one by one: each is put in its
        // place, and the rest of what is shown is left prepared.
        if let Some(arrived) = files_filled(&shown, &current) {
            let filled = self.detail.update(cx, |detail, cx| {
                let mut holding = shown.clone();
                arrived.into_iter().all(|file| {
                    holding = holding.with_file(file.clone());
                    detail.fill_file(&holding, file.id(), cx)
                })
            });
            if filled {
                return;
            }
        }
        self.detail.update(cx, |detail, cx| {
            if let Some(position) = position {
                detail.land_next_on(position);
            }
            detail.carry_visit_into(&current);
            detail.show(&current, cx);
        });
    }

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
        self.show_history(cx);
        self.review.leave_source();
        self.inspected_ref = None;
        self.revealed_ref = None;
        self.pending_ref_tip = None;
        self.pending_head_reveal = false;
        self.sidebar_reveal = None;
        self.history_notice = None;
        self.eye_note = None;
        self.leave_follow_scope();
        self.review.observed_groups_for = None;
        self.suspend_groups(cx);
        self.detail.update(cx, |detail, cx| detail.clear(cx));
        self.project_destination(cx);
        if let Some(window) = window {
            self.history_focus.focus(window, cx);
        }
        self.sync_review_groups(cx);
        self.note_review(cx);
        cx.notify();
    }

    fn choose_repository(
        &mut self,
        location: crate::host::RepositoryLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = None;
        self.detach_review_kept(window, cx);
        self.attach_destination(None, cx);
        self.pending_head_reveal = false;
        self.pending_ref_tip = None;
        self.sidebar_reveal = None;
        self.revealed_ref = None;
        self.eye_note = None;
        self.local
            .update(cx, |local, cx| local.open_location(location, cx));
    }

    fn choose_ref(&mut self, tip: Option<proofread_git::RefTip>, cx: &mut Context<Self>) {
        if self.drop_branch_review(cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.picker = None;
        self.history_notice = None;
        self.pending_ref_tip = None;
        self.pending_head_reveal = false;
        self.leave_follow_scope();
        let target = tip.as_ref().map(|tip| tip.name().to_owned());
        self.show_history(cx);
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

    fn on_local_event(&mut self, event: LocalGitEvent, cx: &mut Context<Self>) {
        self.handle_local_event(event, cx);
        let shown = self
            .local_description
            .as_ref()
            .map(|description| description.metadata().id().to_owned());
        if let Some(commit) = shown {
            self.prepare_review_menu(&commit, cx);
        }
    }

    fn handle_local_event(&mut self, event: LocalGitEvent, cx: &mut Context<Self>) {
        if self.on_update_read(&event, cx) {
            return;
        }
        match event {
            LocalGitEvent::TipsChecked { base, head, result } => {
                self.on_tips_checked(&base, &head, result, cx);
            }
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
                let identity = self.local.read(cx).context_key();
                let Some(identity) = identity else {
                    return;
                };
                if self.observed_repository.as_deref() != Some(identity.as_str()) {
                    self.observed_repository = Some(identity);
                    self.leave_follow_scope();
                    self.local_description = None;
                    if self.local.read(cx).target().is_none() {
                        self.inspected_ref = None;
                    }
                    self.local_outcome = None;
                    let settled = !matches!(
                        self.local.read(cx).state(),
                        LocalRepositoryState::Opening { .. }
                    );
                    let holds_forge = self.keep_forge_through_restore
                        && matches!(self.active, Some(ActiveSource::Forge { .. }));
                    if settled {
                        self.keep_forge_through_restore = false;
                    }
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
                self.project_destination(cx);
                self.verify_follow_landing(cx);
                cx.notify();
            }
            LocalGitEvent::BranchPrepared {
                request,
                review,
                presentation,
            } => {
                let Some(branch) = self.review.branch.as_mut() else {
                    if self.range_diff.as_ref() == Some(&request) {
                        let shown = review.comparison().clone();
                        self.detail.update(cx, |detail, cx| {
                            detail.show_prepared(&shown, *presentation, cx)
                        });
                        cx.notify();
                    }
                    return;
                };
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
                // The re-ask of a deferred close happens on the owned terminal
                // event below, never here, so a pending participant cannot make
                // the handler loop on its own status event.
                cx.notify();
            }
            LocalGitEvent::FetchStatusChanged => {
                cx.notify();
            }
            LocalGitEvent::FetchFinished => {
                if self.review.branch.is_some() {
                    self.check_for_revisions(false, cx);
                }
                self.note_repository_for_waiting(cx);
                cx.notify();
            }
            LocalGitEvent::CheckoutSettled => {
                // The committed context is queued before the close is asked
                // again, so a deferred close cannot complete between a checkout
                // settling and its context reaching the file; the save it starts
                // then keeps that close waiting until on disk.
                self.note_committed_context(cx);
                self.complete_deferred_close(cx);
                cx.notify();
            }
            LocalGitEvent::CheckoutFinished => {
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
                if let Some((request, since, commits)) = self.review.branch.as_ref().map(|branch| {
                    (
                        branch.request().clone(),
                        branch.since().cloned(),
                        branch.commits().cloned(),
                    )
                }) {
                    self.start_branch(request, since, commits, cx);
                } else if self.shown_uncommitted().is_some() {
                    self.read_uncommitted(cx);
                } else if let Some(selected) = self.selected.clone() {
                    if still_listed
                        && self.range_diff.take().is_some()
                        && self.range_diff_request(cx).is_some()
                    {
                        self.sync_range_diff(cx);
                    } else if still_listed {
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
                let reviews = self.provided_reviews(provider, cx)?;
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

    fn provided_reviews(&self, provider: &str, cx: &App) -> Option<Arc<ReviewSet>> {
        let host = self.extensions.read(cx);
        if host.forge_selected().as_deref() != Some(provider) {
            return None;
        }
        host.forge_reviews()
    }

    fn with_comparison<R>(
        &self,
        id: &ComparisonId,
        cx: &App,
        read: impl FnOnce(&Comparison) -> R,
    ) -> Option<R> {
        match &self.active {
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()?
                .commit(id)
                .map(|commit| read(commit.comparison())),
            Some(ActiveSource::Forge { provider }) => self
                .provided_reviews(provider, cx)?
                .comparison(id)
                .map(read),
            Some(ActiveSource::Local) | None => None,
        }
    }

    fn comparison_for(&self, id: &ComparisonId, cx: &App) -> Option<Comparison> {
        self.with_comparison(id, cx, Comparison::clone)
    }

    fn select_comparison(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Local) && self.drop_branch_review(cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        if self.local.read(cx).target().is_none() {
            self.inspected_ref = None;
            self.sidebar_reveal = None;
        }
        self.pending_ref_tip = None;
        self.history_notice = None;
        self.range_anchor = None;
        if self.active == Some(ActiveSource::Local) {
            if self.select_uncommitted(&id, cx) {
                return;
            }
            // A pending or failed preparation is never "showing", so its
            // explicit retry still runs.
            if self.selected.as_ref() == Some(&id) && self.detail.read(cx).shows_comparison(&id) {
                return;
            }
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
        self.project_destination(cx);
        cx.notify();
    }

    fn begin_branch_choice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.local.read(cx).summary().is_none() {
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

    fn choose_branch_target(&mut self, tip: RefTip, window: &mut Window, cx: &mut Context<Self>) {
        self.review.branch_target = Some(tip);
        self.open_picker(PickerKind::BranchFeature, window, cx);
    }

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
        match self.change_to_branch(request, None, window, cx) {
            Ok(true) => self.review.branch_target = None,
            Ok(false) => {}
            Err(_) => {
                self.refocus_editor(cx);
                cx.notify();
            }
        }
    }

    fn branch_request(target: &RefTip, feature: &RefTip) -> BranchRequest {
        let pin = |tip: &RefTip| PinnedRevision::new(tip.display(), tip.oid());
        BranchRequest::new(pin(target), pin(feature), BranchComparisonMode::MergeBase)
    }

    fn show_branch(&mut self, request: BranchRequest, cx: &mut Context<Self>) {
        self.show_branch_since(request, None, cx);
    }

    pub(crate) fn show_branch_since(
        &mut self,
        request: BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        cx: &mut Context<Self>,
    ) {
        self.show_branch_part(request, since, None, cx);
    }

    pub(crate) fn show_branch_part(
        &mut self,
        request: BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        commits: Option<proofread_workspace_store::SavedCommits>,
        cx: &mut Context<Self>,
    ) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        if self.review.branch.as_ref().is_some_and(|branch| {
            branch.request() == &request
                && branch.since() == since.as_ref()
                && branch.commits() == commits.as_ref()
                && branch.is_current()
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
        self.start_branch(request, since, commits, cx);
    }

    fn start_branch(
        &mut self,
        request: BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        commits: Option<proofread_workspace_store::SavedCommits>,
        cx: &mut Context<Self>,
    ) {
        self.cancel_update();
        let mut review = BranchReview::preparing(request, since).with_commits(commits);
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
        self.project_destination(cx);
        self.read_branch(cx);
        self.note_review(cx);
        cx.notify();
    }

    pub(crate) fn read_branch(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.review.branch.as_ref().map(BranchReview::next_read) else {
            return;
        };
        let started = self.local.update(cx, |local, cx| {
            local.request_branch(request, self.visit, cx)
        });
        if let Err(problem) = started {
            if let Some(branch) = self.review.branch.as_mut() {
                branch.failed();
            }
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
    }

    pub(crate) fn set_branch_mode(&mut self, mode: BranchComparisonMode, cx: &mut Context<Self>) {
        let Some(branch) = self.review.branch.as_ref() else {
            return;
        };
        let request = branch.request().in_mode(mode);
        let since = branch
            .since()
            .cloned()
            .map(|since| proofread_workspace_store::SavedSince {
                shown: false,
                ..since
            });
        self.show_branch_since(request, since, cx);
    }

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

    pub(crate) fn toggle_review_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.narrow_review(window, cx) {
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
            self.extensions
                .update(cx, |host, cx| host.show_forge_commits(cx));
        }
        cx.notify();
    }

    pub(crate) fn open_branch_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        self.select_comparison(commit_comparison_id(oid), cx);
    }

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

    fn end_branch_review(&mut self, cx: &mut Context<Self>) {
        self.review.branch = None;
        self.review.pending_update = None;
        self.review.revisions.clear();
        self.local.update(cx, |local, _| local.cancel_branch());
        self.selected = None;
        self.review.leave_group();
        self.note_review(cx);
    }

    fn show_before_branch(&mut self, before: Option<ComparisonId>, cx: &mut Context<Self>) {
        let order = self.comparison_order(cx);
        let target = before
            .filter(|id| order.contains(id) || self.local.read(cx).dirty_checkout(id).is_some())
            .or_else(|| order.into_iter().next());
        if let Some(id) = target {
            self.select_comparison(id, cx);
        }
    }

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
            self.local_outcome = Some(LocalOutcome {
                commit,
                base,
                shown: false,
            });
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
        }
        self.project_destination(cx);
        cx.notify();
    }

    fn follow_file(&mut self, path: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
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
        if self.code.page.shown().is_some() {
            return self.say_of_code(commands::FOLLOW_FROM_THE_DIFF, cx);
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
        let detail = self.detail.read(cx);
        let Some(position) = detail.position() else {
            return;
        };
        if path.is_some_and(|path| detail.file_at_path(path).is_none()) {
            return;
        }
        let Some(path) = path.or(position.path()) else {
            return;
        };
        let Some(file) = FileHistoryPath::from_display(path) else {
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
        self.show_history(cx);
        self.follow = Some(FollowScope::reading(file.clone(), origin));
        self.follow_scroll = VirtualListScrollHandle::new();
        self.pending_follow = None;
        self.spawn_follow_read(file, repository, cx);
        self.history_focus.focus(window, cx);
    }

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
            // this row's file is where that read lands.
            self.detail.update(cx, |detail, _| {
                detail.land_next_on(DetailPosition::at_path(target.path))
            });
            self.show_local_at(target.commit, ComparisonBase::FirstParent, cx);
            self.reveal_selected_row(cx);
            return;
        }
        if self.local.read(cx).has_more() && self.local.read(cx).target().is_none() {
            self.local.update(cx, |local, cx| local.read_further(cx));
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

    pub(crate) fn return_to_review(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.follow.take() else {
            return;
        };
        self.follow_request = self.follow_request.wrapping_add(1);
        self.pending_follow = None;
        self.follow_landing = None;
        let origin = scope.origin();
        let commit = origin.commit.clone();
        let base = origin.base.clone();
        let landing = origin.position.clone();
        self.detail
            .update(cx, |detail, _| detail.land_next_on(landing));
        self.show_local_at(commit, base, cx);
        self.reveal_selected_row(cx);
    }

    fn leave_follow_scope(&mut self) {
        if self.follow.take().is_some() {
            self.follow_request = self.follow_request.wrapping_add(1);
            self.pending_follow = None;
            self.follow_landing = None;
        }
    }

    pub(crate) fn followed(&self) -> Option<&FollowScope> {
        self.follow.as_ref()
    }

    pub(crate) fn selection(&self) -> Option<&ComparisonId> {
        self.selected.as_ref()
    }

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

    fn navigation_order(&self, cx: &App) -> Vec<ComparisonId> {
        if let Some(order) = self.follow_order() {
            return order;
        }
        if self.history_is_searchable(cx)
            && let Some(found) = self.search_order()
        {
            return found;
        }
        if self.active == Some(ActiveSource::Local) {
            self.local.read(cx).row_order()
        } else {
            self.comparison_order(cx)
        }
    }

    fn select_listed(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        if self
            .follow
            .as_ref()
            .is_some_and(|scope| scope.entry(&id).is_some())
        {
            self.select_follow_row(id, cx);
            return;
        }
        if self.search.as_ref().is_some_and(|scope| scope.holds(&id)) && self.follow.is_none() {
            self.select_search_row(id, cx);
            return;
        }
        self.select_comparison(id, cx);
    }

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

    fn select_parent(&mut self, parent: &ComparisonParent, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.review.branch.is_some() {
            return;
        }
        let Some(commit) = self.selected.clone() else {
            return;
        };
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

    /// `None` is the empty tree a root commit is compared with.
    fn resolve_baseline(&self, base: &ComparisonBase) -> Option<ComparisonParent> {
        match base {
            ComparisonBase::Parent(parent) => Some(parent.clone()),
            ComparisonBase::FirstParent => self.local_description.as_ref()?.first_parent().cloned(),
        }
    }

    fn attempted_baseline(&self) -> Option<Option<ComparisonParent>> {
        let outcome = self.local_outcome.as_ref()?;
        if self.selected.as_ref() != Some(&outcome.commit) {
            return None;
        }
        Some(self.resolve_baseline(&outcome.base))
    }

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

    /// A commit's own baseline is its first parent, and the adapter canonicalises
    /// both to one comparison.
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

    fn selected_group_view(&self, cx: &App) -> Option<ReviewGroup> {
        let selected = self.review.selected_group.as_ref()?;
        match self.extensions.read(cx).grouping_state() {
            GroupingState::Ready { groups, .. } => groups.group(selected).cloned(),
            _ => None,
        }
    }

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
        self.with_comparison(member.comparison(), cx, |comparison| {
            if !member.reference().matches(comparison) {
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
                comparison: member.comparison().clone(),
                file: member.file().cloned(),
                label,
            })
        })
        .unwrap_or_else(|| {
            Err(format!(
                "The group “{}” refers to a comparison that is not part of this review.",
                group.title()
            ))
        })
    }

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
                self.review.group_problem = Some(problem);
                cx.notify();
                return false;
            }
        };
        self.review.group_problem = None;
        self.leave_page(window, cx);
        self.select_comparison(resolved.comparison, cx);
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

    fn sections(&self, cx: &App) -> Vec<ReviewSection> {
        match &self.active {
            None => Vec::new(),
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()
                .map(review_source::sample_sections)
                .unwrap_or_default(),
            Some(ActiveSource::Forge { provider }) => self
                .provided_reviews(provider, cx)
                .map(|reviews| review_source::forge_sections(&reviews))
                .unwrap_or_default(),
            Some(ActiveSource::Local) => Vec::new(),
        }
    }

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

    fn reveal_selected_row(&self, cx: &App) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        let Some(selected) = self.selected.as_ref() else {
            return;
        };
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
        if let Some(found) = self.search_order() {
            if let Some(index) = found.iter().position(|row| row == selected) {
                self.search_scroll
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

    fn select_ref_tip(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) {
            return;
        }
        self.sidebar_reveal = None;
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

    fn inspect_ref_tip(&mut self, tip: RefTip, cx: &mut Context<Self>) {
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
            self.show_history(cx);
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
            self.show_history(cx);
            self.revealed_ref = inspected.clone();
            self.inspected_ref = inspected;
            self.reveal_selected_row(cx);
            if marked {
                self.pulse_revealed_row(tip.oid(), cx);
            }
        } else if self.local.read(cx).has_more() {
            self.local.update(cx, |local, cx| local.read_further(cx));
        } else {
            self.pending_ref_tip = None;
            self.history_notice = Some(format!(
                "{} is not part of the history read from this repository.",
                tip.name()
            ));
            cx.notify();
        }
    }

    fn inspected_ref(&self) -> Option<&RefTip> {
        self.inspected_ref.as_ref()
    }

    fn revealed_ref(&self) -> Option<&RefTip> {
        self.revealed_ref.as_ref()
    }

    fn is_checked_out(&self, tip: &RefTip, cx: &App) -> bool {
        match self.local.read(cx).summary().map(|summary| summary.head()) {
            Some(HeadState::Branch { name }) => {
                tip.kind() == RefKind::LocalBranch && tip.name() == format!("refs/heads/{name}")
            }
            _ => false,
        }
    }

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
                let reviews = self.provided_reviews(provider, cx)?;
                let review = review_source::review_of(&reviews, id)?.0.clone();
                Some(SelectedEntry::Forge {
                    review,
                    reviews,
                    comparison: id.clone(),
                })
            }
            None => None,
        }
    }

    fn open_picker(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker_because(kind, None, window, cx);
    }

    fn open_picker_because(
        &mut self,
        kind: PickerKind,
        reason: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        if self.picker.take().is_some() {
            window.close_dialog(cx);
        }
        if kind == PickerKind::Commands {
            self.look_for_file(true, cx);
        }
        if kind == PickerKind::BranchTarget {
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
            PickerKind::Reviews | PickerKind::Repository => {
                let mut rows = self.nearby_rows();
                let reviews = self.review_rows(cx);
                let repositories = self.repository_rows(cx);
                if kind == PickerKind::Reviews {
                    rows.extend(reviews);
                    rows.extend(repositories);
                } else {
                    rows.extend(repositories);
                    rows.extend(reviews);
                }
                rows
            }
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
                self.open_account(&provider, Some(accounts::AccountTask::Waiting), window, cx)
            }
            PickerChoice::FindingAction { finding, key } => {
                self.run_finding_action(&finding, &key, cx)
            }
        }
    }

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
                    commands::CommandTarget::Setting(id) => {
                        format!("proofread-command/setting/{id}")
                    }
                    commands::CommandTarget::Plugin(id) => {
                        format!("proofread-command/plugin/{id}")
                    }
                    commands::CommandTarget::PluginSetting(id, key) => {
                        format!("proofread-command/plugin-setting/{id}/{key}")
                    }
                    commands::CommandTarget::ConnectAccount(provider) => {
                        format!("proofread-command/connect-account/{provider}")
                    }
                };
                let group = command_group(&choice);
                PickerRow {
                    id,
                    label: name,
                    selected: choice.current,
                    hint: choice.unavailable.clone(),
                    group,
                    badge: None,
                    choice: PickerChoice::Command(choice),
                }
            })
            .collect()
    }

    fn choose_checkout(&mut self, tip: proofread_git::RefTip, cx: &mut Context<Self>) {
        self.picker = None;
        // A request that cannot start is answered by the same status line as one
        // that the repository refused; the review on screen is not replaced.
        self.local.update(cx, |local, cx| {
            local.checkout(&tip, cx).ok();
        });
        cx.notify();
    }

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
        let has_rows = command.read(cx).matched_count() > 0;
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
                            .text_size(proofread_theme::BODY)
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
            PickerKind::Reviews | PickerKind::Repository => {
                "Nothing here matches. Enter opens what you typed.".to_owned()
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
        // confirmation) and for Enter (taken from the field below, so it acts in
        // the keypress and not a turn later).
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
                on_plain_enter(move |window, cx| {
                    let Some(index) = highlighted.read(cx).selected_index() else {
                        return false;
                    };
                    choose(row_of(index.section, index.row), window, cx);
                    true
                })
            })
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .id("proofread-picker-title")
                    .px(proofread_theme::INSET)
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
                    .max_h(rems(28.))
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
                            .text_size(proofread_theme::BODY)
                            .text_color(cx.theme().muted_foreground)
                            .child(message)
                    })
                    .on_query({
                        let view = this.clone();
                        move |_, window, cx| {
                            // The rows mark the typed text, so they are built
                            // again for each change to it.
                            window.refresh();
                            if kind != PickerKind::PullRequest && !kind.lists_places() {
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
        if kind.lists_places() {
            if let Some(reason) = self.picker.as_ref().and_then(|picker| picker.reason) {
                notes.push(note(
                    "proofread-compare-needs-repository",
                    Role::Status,
                    reason.to_owned(),
                    cx.theme().foreground,
                ));
            }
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
            let typed = command.clone();
            let opener = this.clone();
            content = content.capture_action(on_plain_enter(move |window, cx| {
                let (matched, path) = {
                    let state = typed.read(cx);
                    (state.matched_count(), state.query(cx).trim().to_owned())
                };
                if matched > 0 || path.is_empty() {
                    return false;
                }
                opener.update(cx, |view, cx| view.open_typed_repository(path, window, cx));
                true
            }));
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
            let typed = command.clone();
            let opener = this.clone();
            content = content.capture_action(on_plain_enter(move |window, cx| {
                let (matched, address) = {
                    let state = typed.read(cx);
                    (state.matched_count(), state.query(cx).trim().to_owned())
                };
                if matched > 0 || address.is_empty() {
                    return false;
                }
                opener.update(cx, |view, cx| view.submit_pull_request(address, window, cx));
                true
            }));
        }
        if kind != PickerKind::PullRequest
            && kind != PickerKind::Repository
            && let Some(problem) = self.local.read(cx).catalog_problem()
        {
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
        if kind.lists_places() {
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
            .px(proofread_theme::INSET)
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
            .w(rem * 46.)
            .bg(cx.theme().popover)
            .p_0()
            .close_button(false)
            // A picker is in and out at once: a palette that fades out would
            // still sit over the window, and take the keys, for a moment after
            // the command it ran had moved on.
            .entrance(DialogEntrance::None)
            .child(content.child(footer))
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    cx.notify();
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

    pub(super) fn fetch_repository(&mut self, remote: Option<String>, cx: &mut Context<Self>) {
        let _ = self.local.update(cx, |local, cx| local.fetch(remote, cx));
    }

    pub(super) fn cancel_fetch(&mut self, cx: &mut Context<Self>) {
        self.local.update(cx, |local, cx| local.cancel_fetch(cx));
    }

    pub(super) fn dismiss_fetch_notice(&mut self, cx: &mut Context<Self>) {
        self.local
            .update(cx, |local, cx| local.clear_fetch_notice(cx));
    }

    fn render_fetch_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let look = proofread_theme::look(cx);
        let bar = || {
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px(proofread_theme::INSET)
                .py_0p5()
                .bg(look.panel)
                .border_b_1()
                .border_color(theme.border)
                .text_size(proofread_theme::SMALL)
        };
        let local = self.local.read(cx);
        if let Some(remote) = local.fetching_remote() {
            let words = match remote {
                Some(name) => format!("Fetching {name}…"),
                None => "Fetching remotes…".to_owned(),
            };
            return Some(
                bar()
                    .id("proofread-fetch-busy")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words.clone())
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(gpui_kit::component::spinner::Spinner::new().xsmall())
                            .child(div().min_w_0().truncate().child(words)),
                    )
                    .child(
                        Button::new("proofread-fetch-cancel")
                            .xsmall()
                            .ghost()
                            .flex_shrink_0()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.cancel_fetch(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        let (message, is_error) = local.fetch_notice()?;
        let message = message.to_owned();
        Some(
            bar()
                .id("proofread-fetch-notice")
                .role(if is_error { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(message.clone())
                .text_color(if is_error {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(div().min_w_0().truncate().child(message))
                .child(
                    Button::new("proofread-fetch-dismiss")
                        .xsmall()
                        .ghost()
                        .flex_shrink_0()
                        .label("Dismiss")
                        .accessibility_label("Dismiss fetch status")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.dismiss_fetch_notice(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_chrome(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_toggle = self.render_sidebar_toggle(cx);
        let commands = self.render_commands_control(window, cx);
        let settings = self.render_settings_control(cx);
        let path = self.render_path(window, cx);
        let theme = cx.theme();
        let (_, provenance) = self.source_identity(cx);
        let in_forge_review =
            matches!(self.active, Some(ActiveSource::Forge { .. })) && self.files_navigator(cx);
        let notice = match provenance {
            _ if in_forge_review => None,
            Some(SourceProvenance::Sample) => Some(("proofread-sample-notice", SAMPLE_NOTICE)),
            Some(SourceProvenance::Extension) => {
                Some(("proofread-extension-notice", EXTENSION_NOTICE))
            }
            _ => None,
        };
        div()
            .id("proofread-titlebar")
            .test_support()
            .flex_shrink_0()
            .h(proofread_theme::at_base(40.))
            // Its ends are ghost buttons: their glyphs, not their edges, stand
            // at the inset.
            .px_2()
            .bg(theme.title_bar)
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.font_family.clone())
            .child(sidebar_toggle)
            .child(titlebar_divider(cx))
            .child(path)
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
            .children(self.unsaved_setting(cx))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .child(commands)
                    .child(settings),
            )
    }

    fn history_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.files_navigator(cx) {
            return self.column_body(window, cx);
        }
        if self.lists_uses(cx) {
            return Self::with_controls(self.uses_tab(window, cx));
        }
        if self.lists_commit_files(cx) {
            return self.commit_files_body(window, cx);
        }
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
                None if !self.local.read(cx).summary().is_some() => {
                    self.local_history_body(window, cx)
                }
                None => {
                    let band = crate::search::band(
                        &self.history_search.input,
                        self.search.as_ref(),
                        self.search_only,
                        cx,
                    );
                    let listed = self.search_only.then_some(self.search.as_ref()).flatten();
                    let list = match listed.filter(|scope| scope.is_asked()) {
                        Some(scope) => {
                            let entity = cx.entity();
                            crate::search::results(scope, &self.search_scroll, entity, window, cx)
                        }
                        None => self.local_history_body(window, cx),
                    };
                    div()
                        .id("proofread-history-searchable")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(band)
                        .child(list)
                        .into_any_element()
                }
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
                             Turn it on under Plugins in the settings, or open the built-in \
                             sample review."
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

    fn local_history_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        enum LocalView {
            Opening(String),
            Failed {
                path: String,
                problem: String,
            },
            RemoteFailed {
                address: String,
                problem: String,
            },
            Unborn {
                name: String,
                head: String,
            },
            Ready {
                rows: usize,
                problem: Option<String>,
                notice: Option<String>,
            },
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

    fn local_graph_body(
        &self,
        rows: usize,
        notice: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
        let gutter_lanes = self
            .local
            .read(cx)
            .graph_rows()
            .iter()
            .map(|row| row.graph().lanes())
            .max()
            .unwrap_or(1);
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
                // The read starts after this frame because a frame only lays rows out.
                let through = range.end + HISTORY_PAGE_SIZE / 2;
                let read = this.local.read(cx);
                if through >= read.graph_rows().len() && read.ready_for_next_page() {
                    cx.defer_in(window, move |this, _, cx| {
                        this.local
                            .update(cx, |local, cx| local.read_through(through, cx))
                    });
                }
                let read = this.local.read(cx);
                let uncounted = this.file_counts.missing(
                    read.graph_rows()
                        .get(range.clone())
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|row| match row {
                            HistoryRow::Commit { index, .. } => read.history_entries().get(*index),
                            _ => None,
                        })
                        .map(proofread_git::HistoryEntry::oid),
                );
                if !uncounted.is_empty() {
                    cx.defer_in(window, move |this, _, cx| this.count_files(uncounted, cx));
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
                let search = this.search.as_ref();
                let mut built = Vec::with_capacity(range.len());
                for index in range {
                    let (entry, at, graph_row) = match graph.get(index) {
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
                                    menu_target: menu_target.as_deref() == Some(id.as_str()),
                                    list_has_keyboard,
                                    on_select: on_select.clone(),
                                    menu: {
                                        let (view, id) = (view.clone(), id.clone());
                                        Rc::new(move |menu, window, cx| {
                                            review_menu::uncommitted_row_menu(
                                                menu,
                                                window,
                                                cx,
                                                &view,
                                                id.clone(),
                                                Some(id.as_str().to_owned()),
                                            )
                                        })
                                    },
                                    keyboard: Some(keyboard.clone()),
                                },
                                search.map_or(history::Sought::Unasked, |search| {
                                    search.sought_above()
                                }),
                                window,
                                cx,
                            ));
                            continue;
                        }
                        Some(HistoryRow::Commit { index: at, graph }) if entries.len() > *at => {
                            (&entries[*at], *at, graph)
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
                        history::RowHints {
                            quiet,
                            column,
                            files: this.file_counts.of(entry.oid()),
                            sought: search.map_or(history::Sought::Unasked, |search| {
                                search.sought(&entry.comparison_id(), at)
                            }),
                        },
                        window,
                        cx,
                    ));
                }
                built
            },
        )
        .track_scroll(&scroll);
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
                    .px(proofread_theme::INSET)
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
                                .child(selectable("words", notice)),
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
                                .child(selectable("words", notice)),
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

    fn comparison_list_body(
        &self,
        sections: Vec<ReviewSection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.comparison_list_body_with(sections, None, cx)
    }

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
        let review = self.files_navigator(cx);
        let files = review || self.lists_commit_files(cx);
        let body = self.history_body(window, cx);
        let uses = self.lists_uses(cx);
        let title = if review {
            "Review"
        } else if uses {
            ColumnTab::Uses.name()
        } else if files {
            ColumnTab::Files.name()
        } else if self.follow.is_some() {
            follow::PANE_TITLE
        } else {
            HISTORY_PANE_TITLE
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-list-column",
                header_id: "proofread-list-column-header",
                title: title.into(),
                focus: &self.history_focus,
                key_context: if uses {
                    crate::USES_KEY_CONTEXT
                } else if files && !self.lists_review_commits(cx) {
                    FILES_KEY_CONTEXT
                } else {
                    HISTORY_KEY_CONTEXT
                },
                heading_band: !self.has_row(),
                surface: Some(proofread_theme::look(cx).column),
            },
            body,
            cx,
        )
        .map(|pane| Self::bind_uses_keys(pane, cx))
        .on_action(cx.listener(|this, _: &ShowFirstFile, window, cx| {
            this.leave_page(window, cx);
            this.detail
                .update(cx, |detail, cx| detail.show_first_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowLastFile, window, cx| {
            this.leave_page(window, cx);
            this.detail
                .update(cx, |detail, cx| detail.show_last_file(cx))
        }))
        .on_action(cx.listener(|this, _: &FocusDiff, window, cx| {
            this.close_narrow_list(window, cx);
            this.leave_page(window, cx);
            // The diff's own body, not the pane around it: the arrow, page and
            // Home/End keys scroll the body only while it holds the focus.
            this.detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx));
        }))
        .on_action(
            cx.listener(|this, _: &SelectPreviousRefTip, _, cx| this.select_ref_tip(false, cx)),
        )
        .on_action(cx.listener(|this, _: &SelectNextRefTip, _, cx| this.select_ref_tip(true, cx)))
        .on_action(cx.listener(|this, _: &SelectPreviousCommit, _, cx| {
            if this.lists_review_commits(cx) {
                this.step_review_commit(false, cx);
            } else {
                this.select_previous_commit(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SelectNextCommit, _, cx| {
            if this.lists_review_commits(cx) {
                this.step_review_commit(true, cx);
            } else {
                this.select_next_commit(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &OpenReviewMenu, window, cx| {
            if !this.lists_review_commits(cx) {
                this.open_review_menu(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ReviewSelection, window, cx| {
            if this.lists_review_commits(cx) {
                this.close_narrow_list(window, cx);
                this.focus_reading(window, cx);
            } else {
                this.review_range_or_open_menu(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ExtendRangeUp, _, cx| {
            if this.lists_review_commits(cx) {
                this.extend_review_commits(false, cx);
            } else {
                this.extend_range(false, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ExtendRangeDown, _, cx| {
            if this.lists_review_commits(cx) {
                this.extend_review_commits(true, cx);
            } else {
                this.extend_range(true, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ClearRange, _, cx| {
            if !this.lists_review_commits(cx) {
                this.clear_range(cx);
            } else if !this.leave_commits(cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &SelectFirstCommit, _, cx| {
            if this.lists_review_commits(cx) {
                this.show_edge_commit(false, cx);
            } else {
                this.select_first_commit(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SelectLastCommit, _, cx| {
            if this.lists_review_commits(cx) {
                this.show_edge_commit(true, cx);
            } else {
                this.select_last_commit(cx);
            }
        }))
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
        let notice = self.review.findings.notice().map(str::to_owned);
        let follow = self.follow_control(cx);
        let editor = self.editor_control(cx);
        self.detail.update(cx, |detail, cx| {
            detail.set_notice(notice, cx);
            detail.set_follow(follow, cx);
            detail.set_editor(editor, cx);
        });
        let page = self.code.page.shown().cloned();
        let key_context = if page.is_some() {
            crate::PAGE_KEY_CONTEXT
        } else {
            DETAIL_KEY_CONTEXT
        };
        let body = if let Some(page) = page {
            div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(page)
                .child(self.plugin_slot.clone())
                .into_any_element()
        } else if let Some((choice, item)) = self.range_menu_item(cx) {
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
                    .child(self.plugin_slot.clone())
                    .into_any_element(),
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
                key_context,
                heading_band: !self.has_row(),
                surface: None,
            },
            body,
            cx,
        )
        .on_action(cx.listener(|this, _: &FocusFileList, window, cx| {
            this.focus_file_list(window, cx);
        }))
    }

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
            .min_h(gpui_kit::relative(DETAIL_COMPARISON_SHARE))
            .overflow_hidden()
            .child(self.detail.clone())
    }

    fn source_options(&self, cx: &App) -> Option<Vec<SourceOption>> {
        let active_provider = match &self.active {
            Some(ActiveSource::Forge { provider }) => Some(provider.clone()),
            _ => None,
        };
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

    fn render_metadata(&self, entry: &SelectedEntry, cx: &mut Context<Self>) -> AnyElement {
        match entry {
            SelectedEntry::Sample(commit) => self.render_sample_metadata(commit, cx),
            SelectedEntry::Forge {
                review,
                reviews,
                comparison,
            } => {
                let Some(comparison) = reviews.comparison(comparison) else {
                    return div().into_any_element();
                };
                let unsupported = self.revision_check_unsupported_by(cx);
                let file_problem = self.detail.read(cx).selected_file_id().and_then(|file| {
                    self.extensions
                        .read(cx)
                        .forge_file_problem(comparison.id(), &file)
                });
                let commits = self.review.description_open.then(|| self.commits_view(cx));
                let identity = (!self.files_navigator(cx)).then(|| {
                    (
                        review.title().to_owned(),
                        review_header::forge_header_facts(review, cx),
                    )
                });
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
                let commit = description.metadata().id();
                let hidden_in = self.hiding_refs(commit, cx);
                render_commit_metadata(description, &state, totals, hidden_in, cx)
            }
            SelectedEntry::Uncommitted => self.render_uncommitted_header(cx),
            SelectedEntry::Branch => match &self.review.branch {
                Some(branch) => self.render_part_band(branch, cx),
                None => div().into_any_element(),
            },
        }
    }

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
            .px(proofread_theme::INSET)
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
                    .text_size(proofread_theme::BODY)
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
                    .min_h_0()
                    .child(
                        div()
                            .max_h_12()
                            .overflow_y_scrollbar()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(selectable("message", metadata.body().to_owned())),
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

    /// How the width under the title bar is shared. The row over the regions
    /// and the regions themselves are drawn from the same numbers.
    fn regions(&self, window: &Window, cx: &App) -> Regions {
        let rem = window.rem_size();
        let taken = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::Pixels::ZERO
        };
        let finish_open = self.finish_is_open(cx);
        let finish_taken = if finish_open {
            crate::FINISH_MIN_WIDTH.to_pixels(rem)
        } else {
            gpui_kit::Pixels::ZERO
        };
        let list_shown = !finish_open || self.list_column_fits_with_finish(window);
        let floor = if finish_open {
            DETAIL_MIN_WIDTH
        } else {
            Self::main_area_floor(self.files_navigator(cx))
        };
        let history_max = if finish_open && list_shown {
            (window.viewport_size().width
                - taken
                - crate::FINISH_INITIAL_WIDTH.to_pixels(rem)
                - crate::DIFF_USEFUL_WIDTH.to_pixels(rem))
            .max(HISTORY_MIN_WIDTH.to_pixels(rem))
        } else {
            (window.viewport_size().width - taken - finish_taken - floor.to_pixels(rem))
                .max(HISTORY_MIN_WIDTH.to_pixels(rem))
        };
        let history_size = self
            .effective_history_width(window, floor)
            .to_pixels(rem)
            .min(history_max);
        let history_taken = if list_shown {
            history_size
        } else {
            gpui_kit::Pixels::ZERO
        };
        let finish_max =
            (window.viewport_size().width - taken - history_taken - floor.to_pixels(rem))
                .max(crate::FINISH_MIN_WIDTH.to_pixels(rem));
        let finish_size = if !list_shown {
            ((window.viewport_size().width - taken) * 0.4).clamp(
                crate::FINISH_MIN_WIDTH.to_pixels(rem),
                crate::FINISH_INITIAL_WIDTH.to_pixels(rem),
            )
        } else {
            crate::FINISH_INITIAL_WIDTH.to_pixels(rem)
        }
        .min(finish_max);
        let covered = finish_open && !self.finish_fits(window);
        let narrow = self.files_navigator(cx) && !self.list_column_fits(window);
        Regions {
            sidebar: if covered {
                gpui_kit::Pixels::ZERO
            } else {
                taken
            },
            list_shown: list_shown && !covered && !narrow,
            list: history_size,
            list_max: history_max,
            finish: finish_size,
            finish_max,
            floor,
        }
    }

    fn render_workspace(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let rem = window.rem_size();
        let sidebar_shown = self.sidebar_shown();
        let sidebar_width = self.effective_sidebar_width(window);
        let finish_open = self.finish_is_open(cx);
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
                .children(self.render_finish_panel(window, cx))
                .into_any_element();
        }
        let Regions {
            list_shown,
            list: history_size,
            list_max: history_max,
            finish: finish_size,
            finish_max,
            floor,
            ..
        } = self.regions(window, cx);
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
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(self.render_detail_pane(window, cx))
                        .children(self.render_narrow_list(window, cx)),
                )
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
                            if list_shown
                                && let Some(width) = sizes.get(1).copied()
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
                            .visible(list_shown)
                            .size(history_size)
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
                            .size(finish_size)
                            .fixed()
                            .size_range(crate::FINISH_MIN_WIDTH.to_pixels(rem)..finish_max)
                            .child(
                                self.render_finish_panel(window, cx)
                                    .unwrap_or_else(|| div().into_any_element()),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// An element that has only just been drawn is not in the tree of the
    /// frame before, so the focus has to be outside the workspace in two
    /// frames running before it is taken back.
    fn take_back_stray_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outside = !window.has_active_dialog(cx)
            && window.focused(cx).is_some()
            && !self.root_focus.contains_focused(window, cx);
        if outside && self.focus_outside_seen {
            self.focus_outside_seen = false;
            if self.narrow_review(window, cx) && !self.review.narrow_list {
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
        if self.narrow_review(window, cx)
            && !self.review.narrow_list
            && self.history_focus.is_focused(window)
        {
            self.detail_focus.focus(window, cx);
        }
        self.follow_window_width(window, cx);
        self.sync_narrow_list(window, cx);
        self.take_back_stray_keyboard(window, cx);
        self.run_held(window, cx);
        if self.sidebar_shown() {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.prepare_since(cx)));
        }
        let listed = self.files_navigator(cx);
        let history = self.reading_a_commit();
        let compare = self
            .review
            .branch
            .as_ref()
            .filter(|branch| !branch.of_uncommitted() && !branch.pinned_by_id())
            .map(|branch| branch.request().mode());
        let room = self.main_area_fits_split(window, listed, self.finish_is_open(cx));
        let narrow = self.lists_open_over_the_diff(window, cx);
        let is_covered = (self.finish_is_open(cx) && !self.finish_fits(window))
            || self.code.page.shown().is_some();
        let names: Option<fn(&str) -> bool> = match self.code_unavailable(cx) {
            Some(_) => None,
            None => Some(code::has_language),
        };
        let sidebar_shown = self.sidebar_shown();
        self.detail.update(cx, |detail, cx| {
            detail.set_names(names, cx);
            detail.set_covered(is_covered);
            detail.set_narrow(narrow);
            detail.set_files_listed(listed);
            detail.set_compare(compare);
            detail.set_history(history);
            detail.set_sidebar_shown(sidebar_shown);
            detail.set_room_for_split(room);
        });
        // The host may have changed since its observers last ran: a frame drawn
        // in the same update as the change must offer what the host offers now.
        self.push_reader_plugin_inputs(cx);
        self.push_finish_inputs(cx);
        if self.finish_is_stale(cx) {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.prepare_finish(cx)));
        }
        if self.handoff_is_stale(cx) {
            cx.defer_in(window, |this, window, cx| this.advance_handoff(window, cx));
        }
        let window_element = div()
            .id("proofread-window")
            .test_support()
            .track_focus(&self.root_focus)
            .key_context(WORKSPACE_KEY_CONTEXT)
            .text_size(proofread_theme::BODY);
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
            .children(self.render_row(window, cx))
            .children(self.render_fetch_status(cx))
            .children(self.render_editor_note(cx))
            .children(self.render_code_note(cx))
            .child(self.render_workspace(window, cx))
    }
}

enum LocalBandState {
    /// The comparison on screen is this baseline's; `None` is the empty tree a
    /// root commit is compared with.
    Ready(Option<ComparisonParent>),
    Preparing(ComparisonParent),
    Unavailable(Option<ComparisonParent>),
}

enum SelectedEntry {
    Sample(SampleCommit),
    Forge {
        review: ReviewMetadata,
        reviews: Arc<ReviewSet>,
        comparison: ComparisonId,
    },
    Local(CommitDescription),
    Branch,
    Uncommitted,
}

pub(crate) const MODES_UNKNOWN: &str =
    "File modes are not known for this review, so a mode-only change cannot be identified.";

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

struct ForgeBandState<'a> {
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
        .px(proofread_theme::INSET)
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
                            .text_size(proofread_theme::BODY)
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .children(facts),
            )
        })
        .when(discloses, |this| {
            this.child(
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
                    .child(selectable("words", problem)),
            )
        })
        .when_some(comparison.files_note().map(str::to_owned), |this, note| {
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
            this.child(commits::render_commits(&commits, cx))
        })
        .into_any_element()
}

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

/// Enter in a one-line field, for `act` to take: it says whether it did.
///
/// What it takes goes no further. The dialog around the field would make a
/// confirmation of it a turn later, for whatever dialog is open by then.
fn on_plain_enter(
    act: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> impl Fn(&gpui_kit::component::input::Enter, &mut Window, &mut App) + 'static {
    move |enter, window, cx| {
        if !enter.secondary && !enter.shift && act(window, cx) {
            cx.stop_propagation();
        }
    }
}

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
        .child(selectable("message", text.to_owned()));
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

struct Regions {
    /// Nothing when the sidebar is not on screen.
    sidebar: Pixels,
    list_shown: bool,
    list: Pixels,
    list_max: Pixels,
    finish: Pixels,
    finish_max: Pixels,
    floor: Rems,
}

struct PaneSpec<'a> {
    pane_id: &'static str,
    header_id: &'static str,
    title: gpui_kit::SharedString,
    focus: &'a FocusHandle,
    key_context: &'static str,
    heading_band: bool,
    surface: Option<gpui_kit::Hsla>,
}

fn render_pane<B: IntoElement>(
    spec: PaneSpec<'_>,
    body: B,
    cx: &App,
) -> impl gpui_kit::StatefulInteractiveElement + IntoElement + use<B> {
    let theme = cx.theme();
    div()
        .id(spec.pane_id)
        .role(Role::Region)
        .test_support()
        .track_focus(spec.focus)
        .tab_stop(true)
        .key_context(spec.key_context)
        .aria_label(spec.title.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .when_some(spec.surface, |this, surface| this.bg(surface))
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
                    .h(proofread_theme::BAND)
                    .px(proofread_theme::INSET)
                    .border_b_1()
                    .border_color(theme.border)
                    .font_family(theme.font_family.clone())
                    .text_size(proofread_theme::BODY)
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().truncate().child(spec.title)),
            )
        })
        .child(body)
}

struct EmptySpec {
    id: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
}

fn render_empty_body(spec: EmptySpec, body_id: &'static str) -> gpui_kit::AnyElement {
    render_empty_body_with(spec, body_id, None)
}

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

fn render_commit_metadata(
    description: &CommitDescription,
    state: &LocalBandState,
    totals: Option<ChangeTotals>,
    hidden_in: Option<Vec<String>>,
    cx: &mut Context<Proofread>,
) -> AnyElement {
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
            div()
                .px(proofread_theme::INSET)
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
                ),
        )
        .child(
            div()
                .id("proofread-commit-facts")
                .px(proofread_theme::INSET)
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
            div().px(proofread_theme::INSET).mt_1().child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(body.to_owned())
                    .max_w(rems(60.))
                    .text_size(proofread_theme::BODY)
                    .text_color(cx.theme().foreground)
                    .child(selectable("message", body.to_owned())),
            ),
        );
    }
    if description.parents().len() > 1 {
        band = band.child(render_parent_choices(description, state, cx));
    }
    band.into_any_element()
}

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

fn render_parent_choices(
    description: &CommitDescription,
    state: &LocalBandState,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let commit = description.commit_comparison().clone();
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
        .px(proofread_theme::INSET)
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

fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn titlebar_divider(cx: &App) -> impl IntoElement {
    div().w_px().h_4().flex_shrink_0().bg(cx.theme().border)
}

fn command_group(choice: &commands::CommandChoice) -> Option<&'static str> {
    if choice.unavailable.is_some() {
        return Some("Unavailable");
    }
    match &choice.target {
        commands::CommandTarget::Registered(id) => match *id {
            "write-line-finding"
            | "write-file-finding"
            | "write-comparison-finding"
            | "edit-finding"
            | "suggest-change"
            | "next-finding"
            | "finding-action"
            | "mark-reviewed"
            | "unreview"
            | "next-thread"
            | "reply-to-thread"
            | "refresh-discussion"
            | "submit-review"
            | "verdict-comment"
            | "verdict-approve"
            | "verdict-request-changes"
            | "send-review"
            | "publication-history"
            | "handoff"
            | "update-review"
            | "check-for-revisions"
            | "run-analyzer"
            | "plugin-runs" => Some("Review"),
            "go-to-file"
            | "next-file"
            | "previous-file"
            | "next-change"
            | "previous-change"
            | "select-previous-line"
            | "select-next-line"
            | "extend-selection-up"
            | "extend-selection-down"
            | "switch-files-view"
            | "switch-diff-layout"
            | "switch-whitespace"
            | "switch-branch-comparison"
            | "show-review-context"
            | "filter-files"
            | "follow-file"
            | "open-in-editor"
            | "return-to-review"
            | "previous-parent"
            | "next-parent" => Some("Diff & navigation"),
            "open-repository"
            | "switch-repository"
            | "review-pull-request"
            | "compare-branches"
            | "check-out-branch"
            | "fetch-repository"
            | "choose-worktree"
            | "inspect-ref"
            | "open-sample"
            | "refresh-waiting"
            | "switch-review"
            | "back-to-repository"
            | "review-selected-commit"
            | "review-uncommitted"
            | "review-new-since"
            | "review-whole-branch"
            | "review-this-commit-only"
            | "review-selected-commits"
            | "continue-review"
            | "review-whats-new"
            | "load-more-history"
            | "search-history" => Some("Repositories & reviews"),
            "plugins" | "settings" | "keyboard-shortcuts" => Some("Settings & accounts"),
            _ => Some("View & window"),
        },
        commands::CommandTarget::Source(_) => Some("Repositories & reviews"),
        commands::CommandTarget::ConnectAccount(_)
        | commands::CommandTarget::Setting(_)
        | commands::CommandTarget::Plugin(_)
        | commands::CommandTarget::PluginSetting(..) => Some("Settings & accounts"),
    }
}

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

    fn open_window(
        cx: &mut TestAppContext,
        repository: &Repository,
    ) -> (AnyWindowHandle, Entity<Proofread>) {
        open_window_at(cx, repository, false)
    }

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
    fn another_review_closes_the_settings(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.open_settings(None, window, cx));
            assert!(window.has_active_dialog(cx));
        })
        .expect("open the settings");
        change_to_branch(cx, handle, &view, repository.request("main", "topic"));
        cx.update_window(handle, |_, window, cx| {
            assert!(view.read(cx).settings.is_none());
            assert!(!window.has_active_dialog(cx));
        })
        .expect("the review alone");
    }

    #[gpui_kit::test]
    fn a_branch_failure_read_before_another_branch_was_shown_is_dropped(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        let other = repository.request("main", "other");

        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, topic.clone());
        assert_eq!(held(cx, &view), 1, "the first read is held");

        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        assert!(branch_is_current(cx, &view, &other));

        deliver_failure(cx, &view, "the first branch could not be read");
        assert_eq!(shown(cx, &view), Some(other.comparison_id()));
        assert_eq!(selected(cx, &view), Some(other.comparison_id()));
        assert!(!failed(cx, &view), "the first read's failure is not shown");
        assert!(branch_is_current(cx, &view, &other));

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

        change_to_branch(cx, handle, &view, other.clone());
        wait_for_commit(cx, &view, &other.comparison_id());
        change_to_branch(cx, handle, &view, topic.clone());

        deliver_failure(cx, &view, "the first visit could not be read");
        assert!(
            !failed(cx, &view),
            "the newer read is not replaced by the first visit's failure"
        );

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

    #[gpui_kit::test]
    fn an_input_before_the_next_frame_acts_on_the_review_that_is_now_active(
        cx: &mut TestAppContext,
    ) {
        use proofread_comparison::Side;
        use proofread_review::{ComparisonContext, FindingTarget};
        use proofread_ui_reader::detail::{DetailAsk, DetailEvent};
        use proofread_ui_reader::pick::LinePick;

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

        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());

        hold(cx, &view, 1);
        change_to_branch(cx, handle, &view, other.clone());
        assert_eq!(held(cx, &view), 1, "the other branch's read is held");
        struct Turn {
            findings_stale: bool,
            coverage_stale: bool,
            discussion_stale: bool,
            scope: Option<proofread_review_id::ReviewKey>,
            b_findings: Vec<(String, String)>,
            notice: Option<String>,
            b_marked: Option<bool>,
            b_findings_after: Vec<(String, String)>,
            notice_after: Option<String>,
            b_marked_after: Option<bool>,
            composer_after: bool,
            b_composer_open: bool,
            b_composer_survived: bool,
            b_findings_after_composer: Vec<(String, String)>,
            b_composer_closed: bool,
            b_reply_after: Option<String>,
            b_reply_settled: bool,
        }
        let turn: Rc<std::cell::RefCell<Option<Turn>>> = Rc::new(std::cell::RefCell::new(None));
        let slot = turn.clone();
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
                    let from_a = |event: DetailEvent| DetailAsk {
                        review: Some(a_key_drawn.clone()),
                        event,
                    };
                    let line = LinePick::one(a_path_drawn.clone(), Side::Modified, b_line);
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
                    view.on_detail_event(
                        &DetailAsk {
                            review: Some(b_key.clone()),
                            event: DetailEvent::WriteOnLine(Some(line)),
                        },
                        window,
                        cx,
                    );
                    let b_composer_open = view.composer_open();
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
                    view.on_detail_event(
                        &DetailAsk {
                            review: Some(b_key.clone()),
                            event: DetailEvent::ComposerDiscard,
                        },
                        window,
                        cx,
                    );
                    let b_composer_closed = !view.composer_open();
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

        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());
        assert_eq!(
            cx.update(|cx| drafted(view.read(cx))),
            vec![(a_id.as_str().to_owned(), "A's private note".to_owned())],
            "the action before the frame left A's draft as it was"
        );
    }

    #[gpui_kit::test]
    fn a_periodic_check_draws_the_window_only_for_something_new(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window_with_state(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());
        let drawn = Rc::new(std::cell::Cell::new(0));
        let _subscription = cx.update(|cx| {
            let drawn = drawn.clone();
            cx.observe(&view, move |_, _| drawn.set(drawn.get() + 1))
        });
        let mut notified = |act: &mut dyn FnMut(&mut Proofread, &mut Context<Proofread>)| {
            drawn.set(0);
            view.update(cx, |view, cx| act(view, cx));
            cx.run_until_parked();
            drawn.get() > 0
        };
        let (base, head) = (topic.base().clone(), topic.head().clone());

        assert!(
            !notified(&mut |view, cx| view.check_for_revisions(false, cx)),
            "a check that finds the branches where they were"
        );
        {
            let on_disk =
                git2::Repository::open(repository.directory.path()).expect("a repository");
            let tip = on_disk
                .revparse_single("refs/heads/topic")
                .and_then(|tip| tip.peel_to_commit())
                .expect("the feature's tip");
            on_disk
                .commit(
                    Some("refs/heads/topic"),
                    &signature(1_709_550_000),
                    &signature(1_709_550_000),
                    "Go on",
                    &tip.tree().expect("its tree"),
                    &[&tip],
                )
                .expect("a newer commit");
        }
        assert!(
            notified(&mut |view, cx| view.check_for_revisions(false, cx)),
            "the feature moved"
        );
        assert!(
            !notified(&mut |view, cx| view.check_for_revisions(false, cx)),
            "the same move again"
        );
        let failed = || Err("the disk is gone".to_owned());
        assert!(
            notified(&mut |view, cx| view.on_tips_checked(&base, &head, failed(), cx)),
            "a check that failed"
        );
        assert!(
            !notified(&mut |view, cx| view.on_tips_checked(&base, &head, failed(), cx)),
            "the same failure again"
        );
        assert!(
            notified(&mut |view, cx| view.check_for_revisions(false, cx)),
            "the failure is over"
        );
        assert!(
            notified(&mut |view, cx| view.check_for_revisions(true, cx)),
            "a check the reviewer asked for"
        );
    }

    #[gpui_kit::test]
    fn a_close_waits_for_the_newest_record_of_the_review(cx: &mut TestAppContext) {
        let repository = Repository::new();
        let (handle, view) = open_window_with_state(cx, &repository);
        open_repository(cx, handle, &view, &repository);
        let topic = repository.request("main", "topic");
        change_to_branch(cx, handle, &view, topic.clone());
        wait_for_commit(cx, &view, &topic.comparison_id());
        let saved = || {
            crate::review_index::beside(&crate::state::StateStore::at(
                repository.sources.path().join("workspace.json"),
            ))
            .all()
        };
        assert_eq!(saved().len(), 1, "the open review has its record");
        assert!(!saved()[0].work, "with nothing done in it yet");

        let visual = &mut gpui_kit::VisualTestContext::from_window(handle, cx);
        view.update(visual, |view, cx| {
            view.mark_reviewed_and_next(cx);
            assert!(
                view.named_review().expect("the open review").work,
                "the session knows at once"
            );
            assert!(!view.reviews.are_written(), "the disk is told in its turn");
            assert!(!view.state_flushed(cx), "and a close waits for it");
        });
        assert!(!visual.simulate_close(), "the window stays for the write");
        visual.run_until_parked();
        assert!(saved()[0].work, "the newest record was written");
        assert!(
            visual.cx.windows().is_empty(),
            "the close went on once it was"
        );
    }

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
