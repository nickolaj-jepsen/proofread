mod actions;
mod analyzers;
mod arrivals;
mod assets;
mod branch;
mod close_guard;
mod code;
mod code_approvals;
mod coverage;
mod device_files;
mod editor;
mod filters;
mod findings;
mod follow;
mod found;
mod groups;
mod host;
pub mod identity;
mod local_git;
#[cfg(target_os = "macos")]
mod macos;
mod notices;
mod preferences;
mod publications;
mod replies;
mod review_files;
mod review_index;
mod review_name;
mod review_source;
mod review_state;
mod revisions;
mod runs;
mod scope;
mod search;
mod standing;
pub mod state;
mod tools;
#[cfg(test)]
mod ui_sources;
mod view;
mod words;

pub use arrivals::{ArrivalSender, Arrivals, arrivals, follow_arrivals};
pub use code::set_code_service;
pub use editor::set_environment;
pub use host::RepositoryLocation;
pub use notices::{NoticeService, probe_notice_service};
pub use preferences::AppPreferences;
use preferences::Zoom;
pub use proofread_extensions::ExtensionSources;
use proofread_extensions::{DirectoryKind, current_app_directory};
pub use proofread_remote_client::{Connector, RemoteLocation};
use proofread_ui_discussion::{BackToReply, PostReply};
use proofread_ui_findings::EditFinding;
use proofread_ui_reader::source_page::{LeaveSource, SOURCE_KEY_CONTEXT};
use proofread_ui_reader::{
    CODE_CARD_KEY_CONTEXT, ChooseName, CloseCodeCard, LeaveNames, NAMES_KEY_CONTEXT, NextName,
    PreviousName, ShowDefinition, ShowUses,
};
use proofread_ui_reader::{
    DETAIL_KEY_CONTEXT, GoToFile, ShowNextChange, ShowNextFile, ShowPreviousChange,
    ShowPreviousFile, SwitchDiffLayout, SwitchFilesView, SwitchWhitespace, WORKSPACE_KEY_CONTEXT,
};
pub use state::StateStore;
pub use view::Proofread;

use std::path::PathBuf;
use std::sync::Arc;

use proofread_remote_client::{RemoteHosts, SshConnector};

use gpui_kit::component::ActiveTheme as _;
#[cfg(debug_assertions)]
use gpui_kit::component::ToggleInspector;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Application, Bounds, Entity, KeyBinding, Pixels,
    QuitMode, Rems, Result, Size, Task, TitlebarOptions, WindowBounds, WindowOptions, size,
};
use proofread_theme::at_base;
use proofread_ui_discussion::REPLY_CONFIRM_KEY_CONTEXT;

const APP_ID: &str = "dev.proofread.Proofread";

gpui_kit::actions!(
    proofread,
    [
        QuitProofread,
        #[cfg(target_os = "macos")]
        NewProofreadWindow,
        #[cfg(target_os = "macos")]
        CloseWindow,
        #[cfg(target_os = "macos")]
        MinimizeWindow,
        #[cfg(target_os = "macos")]
        ZoomWindow,
        #[cfg(target_os = "macos")]
        ToggleFullScreen,
        ToggleSidebar,
        OpenCommandPalette,
        OpenSettings,
        ShowShortcuts,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        SidebarPrevious,
        SidebarNext,
        SidebarFirst,
        SidebarLast,
        SidebarChoose,
        SidebarExpand,
        SidebarCollapse,
        SidebarToggleEye,
        SidebarToggleSearch,
        SelectPreviousCommit,
        SelectNextCommit,
        OpenReviewMenu,
        ReviewSelection,
        ExtendRangeUp,
        ExtendRangeDown,
        ClearRange,
        SelectFirstCommit,
        SelectLastCommit,
        ShowFirstFile,
        ShowLastFile,
        FocusDiff,
        FocusFileList,
        SelectPreviousParent,
        SelectNextParent,
        SelectPreviousGroup,
        SelectNextGroup,
        SelectFirstGroup,
        SelectLastGroup,
        ShowPreviousGroupMember,
        ShowNextGroupMember,
        SelectPreviousRefTip,
        SelectNextRefTip,
        OpenRepository,
        SwitchRepository,
        SwitchReview,
        OpenPullRequest,
        ChooseWorktree,
        InspectRef,
        CheckoutBranch,
        FetchRepository,
        CompareBranches,
        ToggleBranchMode,
        ToggleReviewContext,
        LoadMoreHistory,
        SearchHistory,
        FollowFile,
        OpenInEditor,
        ReturnToReview,
        SelectPreviousLine,
        SelectNextLine,
        ExtendSelectionUp,
        ExtendSelectionDown,
        WriteLineFinding,
        WriteFileFinding,
        ShowNextFinding,
        MarkReviewedAndNext,
        UnmarkReviewed,
        ShowNextThread,
        UpdateReview,
        ReviewWhatsNew,
        SubmitReview,
        SendReview,
        ChooseCommentVerdict,
        ChooseApproveVerdict,
        ChooseRequestChangesVerdict,
        CloseFinishReview,
        GoBack,
        GoForward,
        PreviousFound,
        NextFound,
        FirstFound,
        LastFound,
        OpenFound,
        OpenFoundGroup,
        CloseFoundGroup,
    ]
);

pub const APP_NAME: &str = "Proofread";

pub const INITIAL_WINDOW_SIZE: Size<Rems> = size(at_base(1260.), at_base(675.));

/// Wide enough for the three regions side by side, and too narrow for the list
/// beside a useful diff, so a review is read here in one pane.
pub const MIN_WINDOW_SIZE: Size<Rems> = size(at_base(728.), at_base(462.));

/// Comfortable initial width of the repository sidebar.
pub const SIDEBAR_INITIAL_WIDTH: Rems = at_base(232.);

pub const SIDEBAR_COLLAPSE_WIDTH: Rems = at_base(1140.);

/// With the list column's and the main area's minima it is what the minimum
/// window width is made of, so all three regions fit side by side.
pub const SIDEBAR_MIN_WIDTH: Rems = at_base(144.);

/// Comfortable initial width of the list column.
pub const HISTORY_INITIAL_WIDTH: Rems = at_base(340.);

pub const HISTORY_MIN_WIDTH: Rems = at_base(288.);

pub const DETAIL_MIN_WIDTH: Rems = at_base(288.);

pub const DETAIL_COMPARISON_MIN_HEIGHT: Rems = at_base(104.);

pub const DETAIL_COMPARISON_SHARE: f32 = 0.5;

const SIDEBAR_KEY_CONTEXT: &str = "ProofreadSidebar";

const HISTORY_KEY_CONTEXT: &str = "ProofreadHistory";

/// The single keys of the history's list: none of them while a field of its
/// column is typed in.
const HISTORY_SINGLE_KEYS: &str = "ProofreadHistory && !Input";

const HISTORY_SEARCH_KEY_CONTEXT: &str = "ProofreadHistorySearch";

const FINISH_KEY_CONTEXT: &str = "ProofreadFinish";

const FINISH_SINGLE_KEYS: &str = "ProofreadFinish && !Input";

const WORKSPACE_SINGLE_KEYS: &str = "ProofreadWorkspace && !Input";

pub const FINISH_MIN_WIDTH: Rems = at_base(288.);

/// Comfortable initial width of the Finish review panel.
pub const FINISH_INITIAL_WIDTH: Rems = at_base(520.);

const FILE_FILTER_KEY_CONTEXT: &str = "ProofreadFileFilter";

const COLUMN_CONTROLS_KEY_CONTEXT: &str = "ProofreadColumnControls";

const SETTINGS_KEY_CONTEXT: &str = "ProofreadSettings";

const FILES_KEY_CONTEXT: &str = "ProofreadFiles";

/// `Input` is the text field component's own key context.
const FILES_SINGLE_KEYS: &str = "ProofreadFiles && !Input";

const FOUND_KEY_CONTEXT: &str = "ProofreadFound";

/// The overlay with what was looked up of a name.
const LOOKUP_KEY_CONTEXT: &str = "ProofreadLookup";

pub const DIFF_USEFUL_WIDTH: Rems = at_base(450.);

const GROUPS_KEY_CONTEXT: &str = "ProofreadGroups";

pub const GROUPS_MAX_HEIGHT: Rems = at_base(200.);

pub fn min_window_size(cx: &App) -> Size<Pixels> {
    let rem = cx.theme().font_size;
    size(
        MIN_WINDOW_SIZE.width.to_pixels(rem),
        MIN_WINDOW_SIZE.height.to_pixels(rem),
    )
}

/// A key held with the system's main modifier: Cmd on macOS, where Ctrl moves
/// the cursor in a text field, and Ctrl everywhere else.
macro_rules! primary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub fn init(cx: &mut App) {
    // Notifications carry it.
    cx.set_app_identity(APP_ID, "Proofread");
    gpui_kit::init(cx);
    proofread_theme::install(cx);
    proofread_extensions::init(cx);
    proofread_ui_text::init(cx);
    cx.on_action(|_: &QuitProofread, cx| close_guard::request_quit(cx));
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &NewProofreadWindow, cx| open_user_window(None, None, cx));
    cx.on_action(|_: &OpenCommandPalette, cx| view::open_palette_in_active_window(cx));
    cx.on_action(|_: &OpenSettings, cx| view::open_settings_in_active_window(cx));
    cx.on_action(|_: &ZoomIn, cx| view::zoom_active_window(Zoom::In, cx));
    cx.on_action(|_: &ZoomOut, cx| view::zoom_active_window(Zoom::Out, cx));
    cx.on_action(|_: &ResetZoom, cx| view::zoom_active_window(Zoom::Reset, cx));
    let detail_single_keys = format!("{DETAIL_KEY_CONTEXT} && !Input");
    let detail_single_keys = Some(detail_single_keys.as_str());
    let choosing_a_name = format!("{NAMES_KEY_CONTEXT} > Diff");
    let choosing_a_name = Some(choosing_a_name.as_str());
    cx.bind_keys([
        KeyBinding::new(primary!("q"), QuitProofread, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-w", CloseWindow, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new(primary!("b"), ToggleSidebar, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(primary!("k"), OpenCommandPalette, None),
        KeyBinding::new(primary!(","), OpenSettings, None),
        KeyBinding::new("?", ShowShortcuts, Some(WORKSPACE_SINGLE_KEYS)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-?", ShowShortcuts, None),
        // A plus is a key of its own on some layouts and a shifted one on
        // others. The last is the one the palette shows.
        KeyBinding::new(primary!("shift-="), ZoomIn, None),
        KeyBinding::new(primary!("shift-+"), ZoomIn, None),
        KeyBinding::new(primary!("="), ZoomIn, None),
        KeyBinding::new(primary!("+"), ZoomIn, None),
        KeyBinding::new(primary!("-"), ZoomOut, None),
        KeyBinding::new(primary!("0"), ResetZoom, None),
        KeyBinding::new("up", SidebarPrevious, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("down", SidebarNext, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("home", SidebarFirst, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("end", SidebarLast, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("enter", SidebarChoose, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("space", SidebarChoose, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("right", SidebarExpand, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("left", SidebarCollapse, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("h", SidebarToggleEye, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("/", SidebarToggleSearch, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("shift-f10", OpenReviewMenu, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("menu", OpenReviewMenu, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("up", SelectPreviousCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirstCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("end", SelectLastCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-up", ExtendRangeUp, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-down", ExtendRangeDown, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("escape", ClearRange, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("enter", ReviewSelection, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-f10", OpenReviewMenu, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("menu", OpenReviewMenu, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("[", ShowPreviousFile, detail_single_keys),
        KeyBinding::new("]", ShowNextFile, detail_single_keys),
        KeyBinding::new("p", ShowPreviousChange, detail_single_keys),
        KeyBinding::new("n", ShowNextChange, detail_single_keys),
        KeyBinding::new("up", ShowPreviousFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("down", ShowNextFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("home", ShowFirstFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("end", ShowLastFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("[", ShowPreviousFile, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("]", ShowNextFile, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("p", ShowPreviousChange, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("n", ShowNextChange, Some(FILES_SINGLE_KEYS)),
        // The file filter's own buttons sit in the file list's pane, where Enter
        // moves into the diff; inside them Enter presses the focused button.
        KeyBinding::new("enter", gpui_kit::NoAction, Some(FILE_FILTER_KEY_CONTEXT)),
        KeyBinding::new(
            "enter",
            gpui_kit::NoAction,
            Some(COLUMN_CONTROLS_KEY_CONTEXT),
        ),
        KeyBinding::new("r", MarkReviewedAndNext, detail_single_keys),
        KeyBinding::new("u", UnmarkReviewed, detail_single_keys),
        KeyBinding::new("r", MarkReviewedAndNext, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("u", UnmarkReviewed, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("enter", FocusDiff, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("escape", FocusFileList, Some(DETAIL_KEY_CONTEXT)),
        KeyBinding::new("o", SwitchFilesView, detail_single_keys),
        KeyBinding::new("v", SwitchDiffLayout, detail_single_keys),
        KeyBinding::new("w", SwitchWhitespace, detail_single_keys),
        KeyBinding::new("o", SwitchFilesView, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("v", SwitchDiffLayout, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("w", SwitchWhitespace, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new(primary!("g"), GoToFile, Some(WORKSPACE_KEY_CONTEXT)),
        // The Kit's own bindings in its `Diff` context scroll instead; these are
        // bound after them in the same context, so they win.
        KeyBinding::new("up", SelectPreviousLine, Some("Diff")),
        KeyBinding::new("down", SelectNextLine, Some("Diff")),
        KeyBinding::new("shift-up", ExtendSelectionUp, Some("Diff")),
        KeyBinding::new("shift-down", ExtendSelectionDown, Some("Diff")),
        KeyBinding::new("up", SelectPreviousGroup, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextGroup, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirstGroup, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new("end", SelectLastGroup, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new("left", ShowPreviousGroupMember, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new("right", ShowNextGroupMember, Some(GROUPS_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("up"),
            SelectPreviousRefTip,
            Some(HISTORY_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("down"),
            SelectNextRefTip,
            Some(HISTORY_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("p"),
            SelectPreviousParent,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(primary!("n"), SelectNextParent, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(primary!("o"), OpenRepository, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("shift-o"),
            SwitchRepository,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(primary!("j"), SwitchReview, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(primary!("r"), FetchRepository, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("shift-p"),
            OpenPullRequest,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-w"),
            ChooseWorktree,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(primary!("shift-b"), InspectRef, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("shift-c"),
            CheckoutBranch,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-d"),
            CompareBranches,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-t"),
            ToggleBranchMode,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-h"),
            ToggleReviewContext,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(primary!("l"), LoadMoreHistory, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(primary!("f"), SearchHistory, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("/", SearchHistory, Some(HISTORY_SINGLE_KEYS)),
        // The search's buttons sit in the history's pane, where Enter opens the
        // selected commit's menu; inside them Enter presses the focused button.
        KeyBinding::new(
            "enter",
            gpui_kit::NoAction,
            Some(HISTORY_SEARCH_KEY_CONTEXT),
        ),
        KeyBinding::new("c", WriteLineFinding, detail_single_keys),
        KeyBinding::new("shift-c", WriteFileFinding, detail_single_keys),
        KeyBinding::new("c", WriteLineFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("shift-c", WriteFileFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("e", EditFinding, detail_single_keys),
        KeyBinding::new("e", EditFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("c", WriteLineFinding, Some(FINISH_SINGLE_KEYS)),
        KeyBinding::new("shift-c", WriteFileFinding, Some(FINISH_SINGLE_KEYS)),
        KeyBinding::new("e", EditFinding, Some(FINISH_SINGLE_KEYS)),
        KeyBinding::new("f", ShowNextFinding, detail_single_keys),
        KeyBinding::new("f", ShowNextFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("t", ShowNextThread, detail_single_keys),
        KeyBinding::new("t", ShowNextThread, Some(FILES_SINGLE_KEYS)),
        // Posting a reply is a different chord from reviewing it, so a second
        // press of the one cannot become the other.
        KeyBinding::new(
            primary!("shift-enter"),
            PostReply,
            Some(REPLY_CONFIRM_KEY_CONTEXT),
        ),
        KeyBinding::new("escape", BackToReply, Some(REPLY_CONFIRM_KEY_CONTEXT)),
        // Submitting a review is its own command, and sending it is a different
        // chord from reviewing it, so a second press of the one cannot become
        // the other.
        KeyBinding::new("s", SubmitReview, Some(WORKSPACE_SINGLE_KEYS)),
        KeyBinding::new("1", ChooseCommentVerdict, Some(WORKSPACE_SINGLE_KEYS)),
        KeyBinding::new("2", ChooseApproveVerdict, Some(WORKSPACE_SINGLE_KEYS)),
        KeyBinding::new(
            "3",
            ChooseRequestChangesVerdict,
            Some(WORKSPACE_SINGLE_KEYS),
        ),
        KeyBinding::new("escape", CloseFinishReview, Some(FINISH_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("shift-enter"),
            SendReview,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(primary!("shift-f"), FollowFile, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            primary!("shift-e"),
            OpenInEditor,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-r"),
            ReturnToReview,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-u"),
            UpdateReview,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            primary!("shift-n"),
            ReviewWhatsNew,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new("alt-left", GoBack, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("alt-right", GoForward, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("f12", ShowDefinition, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("shift-f12", ShowUses, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("alt-left", GoBack, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("alt-right", GoForward, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("f12", ShowDefinition, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("shift-f12", ShowUses, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("d", ShowDefinition, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("shift-d", ShowUses, Some(LOOKUP_KEY_CONTEXT)),
        KeyBinding::new("escape", LeaveSource, Some(SOURCE_KEY_CONTEXT)),
        KeyBinding::new("d", ShowDefinition, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("shift-d", ShowUses, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("d", ShowDefinition, detail_single_keys),
        KeyBinding::new("shift-d", ShowUses, detail_single_keys),
        // After the Kit's own and the lines' keys, which are of the same
        // context: the one bound last wins.
        KeyBinding::new("left", PreviousName, choosing_a_name),
        KeyBinding::new("right", NextName, choosing_a_name),
        KeyBinding::new("enter", ChooseName, choosing_a_name),
        KeyBinding::new("escape", LeaveNames, choosing_a_name),
        KeyBinding::new("up", PreviousName, Some(CODE_CARD_KEY_CONTEXT)),
        KeyBinding::new("down", NextName, Some(CODE_CARD_KEY_CONTEXT)),
        KeyBinding::new("escape", CloseCodeCard, Some(CODE_CARD_KEY_CONTEXT)),
        KeyBinding::new("up", PreviousFound, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("down", NextFound, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("home", FirstFound, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("end", LastFound, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("enter", OpenFound, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("right", OpenFoundGroup, Some(FOUND_KEY_CONTEXT)),
        KeyBinding::new("left", CloseFoundGroup, Some(FOUND_KEY_CONTEXT)),
    ]);
}

pub fn application() -> Application {
    let application = gpui_kit::application()
        .with_assets(assets::Assets)
        .with_quit_mode(QuitMode::Explicit);
    #[cfg(target_os = "macos")]
    macos::register(&application);
    application
}

/// The window opens on a later turn of the loop, and dropping the task cancels
/// the request, so a caller that needs neither value detaches it.
pub type Opening = Task<Result<(AnyWindowHandle, Entity<Proofread>)>>;

pub fn open(cx: &mut App) -> Opening {
    open_with(ExtensionSources::from_environment(), cx)
}

pub fn open_with(sources: ExtensionSources, cx: &mut App) -> Opening {
    open_with_state(sources, None, cx)
}

pub fn open_with_state(
    sources: ExtensionSources,
    state: Option<StateStore>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, None, ssh_connector(), cx)
}

pub fn open_with_repository(
    sources: ExtensionSources,
    state: Option<StateStore>,
    repository: PathBuf,
    cx: &mut App,
) -> Opening {
    let repository = RepositoryLocation::Local(repository);
    open_window(sources, state, false, Some(repository), ssh_connector(), cx)
}

pub fn open_with_connector(
    sources: ExtensionSources,
    state: Option<StateStore>,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, None, connector, cx)
}

pub fn open_with_location(
    sources: ExtensionSources,
    state: Option<StateStore>,
    location: RepositoryLocation,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, Some(location), connector, cx)
}

pub fn launch(repository: Option<RepositoryLocation>, arrivals: Option<Arrivals>, cx: &mut App) {
    init(cx);
    #[cfg(target_os = "macos")]
    macos::install(cx);

    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty()
            && (!cfg!(target_os = "macos") || close_guard::is_quit_requested(cx))
        {
            cx.quit();
        }
    })
    .detach();

    open_user_window(repository, arrivals, cx);
}

fn open_user_window(
    repository: Option<RepositoryLocation>,
    arrivals: Option<Arrivals>,
    cx: &mut App,
) {
    let state = StateStore::from_environment();
    let state_unavailable = state.is_none();
    let opening = open_window_with_preferences(
        current_app_directory(DirectoryKind::Config),
        ExtensionSources::from_environment(),
        state,
        state_unavailable,
        repository,
        ssh_connector(),
        cx,
    );
    cx.spawn(async move |cx| {
        let (window, view) = opening.await.expect("failed to open the Proofread window");
        if let Some(arrivals) = arrivals {
            cx.update(|cx| follow_arrivals(window, &view, arrivals, cx));
        }
    })
    .detach();
}

pub fn open_without_state_directory(sources: ExtensionSources, cx: &mut App) -> Opening {
    open_window(sources, None, true, None, ssh_connector(), cx)
}

pub(crate) fn ssh_connector() -> Arc<dyn Connector> {
    Arc::new(SshConnector::from_environment())
}

/// Windows opened through [`open_user_window`] use the reviewer's own
/// preferences; every other window's are kept with its state, or nowhere.
fn open_window(
    sources: ExtensionSources,
    state: Option<StateStore>,
    state_unavailable: bool,
    repository: Option<RepositoryLocation>,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    let preferences = state
        .as_ref()
        .and_then(|state| Some(state.path().parent()?.join("config")));
    open_window_with_preferences(
        preferences,
        sources,
        state,
        state_unavailable,
        repository,
        connector,
        cx,
    )
}

fn open_window_with_preferences(
    preferences: Option<PathBuf>,
    sources: ExtensionSources,
    state: Option<StateStore>,
    state_unavailable: bool,
    repository: Option<RepositoryLocation>,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    let preferences = AppPreferences::open(preferences, cx);
    // Before the window is sized and drawn, so neither jumps.
    preferences.read(cx).text().apply(cx);
    let options = window_options(cx);
    let remote_hosts = Arc::new(RemoteHosts::new(connector));
    gpui_kit::open_window(options, cx, move |window, cx| {
        let theme = preferences.read(cx).get(&proofread_preferences::THEME);
        proofread_theme::set_appearance(preferences::appearance(theme), window, cx);
        proofread_theme::follow_appearance(window, cx);
        cx.new(|cx| {
            let mut view = Proofread::with_sources_and_state(
                sources,
                state,
                preferences,
                repository,
                remote_hosts,
                window,
                cx,
            );
            if state_unavailable {
                view.mark_state_unavailable(cx);
            }
            view
        })
    })
}

fn window_options(cx: &App) -> WindowOptions {
    let rem = cx.theme().font_size;
    let initial_size = size(
        INITIAL_WINDOW_SIZE.width.to_pixels(rem),
        INITIAL_WINDOW_SIZE.height.to_pixels(rem),
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            initial_size,
            cx,
        ))),
        window_min_size: Some(min_window_size(cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    }
}
