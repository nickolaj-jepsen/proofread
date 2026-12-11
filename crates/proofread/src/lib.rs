//! Proofread's application composition boundary.
//!
//! [`application`] and [`launch`] are the production bootstrap used by the
//! desktop binary. Tests and future hosts compose the same window through
//! [`init`] and [`open`], so the exercised view is the one Proofread ships.

mod actions;
mod analyzers;
mod assets;
mod branch;
mod close_guard;
mod coverage;
mod filters;
mod findings;
mod follow;
mod groups;
mod host;
pub mod identity;
mod local_git;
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
mod standing;
pub mod state;
mod tools;
#[cfg(test)]
mod ui_sources;
mod view;
mod words;

pub use proofread_extensions::ExtensionSources;
// The reply's confirmation actions are declared beside the card that handles
// them, in the window's `proofread` namespace; the window binds their keys.
use proofread_ui_discussion::{BackToReply, PostReply};
// The card's Edit action is declared beside the card that shows its key, in the
// window's `proofread` namespace; the window binds its keys.
use proofread_ui_findings::EditFinding;
// The diff's file and change navigation and the key contexts its controls look
// keys up in are declared beside the reader that names them; the window binds
// their keys.
pub use host::RepositoryLocation;
pub use proofread_remote_client::{Connector, RemoteLocation};
use proofread_ui_reader::{
    DETAIL_KEY_CONTEXT, GoToFile, ShowNextChange, ShowNextFile, ShowPreviousChange,
    ShowPreviousFile, SwitchDiffLayout, SwitchFilesView, WORKSPACE_KEY_CONTEXT,
};
pub use state::StateStore;
pub use view::Proofread;

use std::path::PathBuf;
use std::sync::Arc;

use proofread_remote_client::{RemoteHosts, SshConnector};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Application, Bounds, Entity, KeyBinding, Pixels,
    QuitMode, Rems, Result, Size, Task, TitlebarOptions, WindowBounds, WindowOptions, rems, size,
};
use proofread_ui_discussion::REPLY_CONFIRM_KEY_CONTEXT;
// The Kit's inspector action. In debug builds the Kit binds it to Ctrl+Shift+I
// (Cmd+Alt+I on macOS); the palette's "Toggle inspector" row shows that key.
#[cfg(debug_assertions)]
use gpui_kit::component::ToggleInspector;

gpui_kit::actions!(
    proofread,
    [
        /// Quit, as closing every window would: a finding still being typed
        /// holds it back.
        QuitProofread,
        /// Show or hide the repository sidebar.
        ToggleSidebar,
        /// Open the command palette: every command by its task name and its key.
        OpenCommandPalette,
        /// Move the sidebar's cursor to the previous choice.
        SidebarPrevious,
        /// Move the sidebar's cursor to the next choice.
        SidebarNext,
        /// Move the sidebar's cursor to the first choice.
        SidebarFirst,
        /// Move the sidebar's cursor to the last choice.
        SidebarLast,
        /// Choose what the sidebar's cursor is on: show that history.
        SidebarChoose,
        /// Open the remote the sidebar's cursor is on, listing its branches.
        SidebarExpand,
        /// Close the remote the sidebar's cursor is on.
        SidebarCollapse,
        /// Hide or show the refs of the row the sidebar's cursor is on.
        SidebarToggleEye,
        /// Move the history selection to the previous comparison.
        SelectPreviousCommit,
        /// Move the history selection to the next comparison.
        SelectNextCommit,
        /// Open the Review menu of the selected commit in the history.
        OpenReviewMenu,
        /// Review the history's selected range of commits, or, without one,
        /// open the selected commit's Review menu.
        ReviewSelection,
        /// Extend the history's range of commits to the previous row.
        ExtendRangeUp,
        /// Extend the history's range of commits to the next row.
        ExtendRangeDown,
        /// Leave the history's range of commits for its last row alone.
        ClearRange,
        /// Move the history selection to the first comparison.
        SelectFirstCommit,
        /// Move the history selection to the last comparison.
        SelectLastCommit,
        /// Reveal the first file of the displayed comparison.
        ShowFirstFile,
        /// Reveal the last file of the displayed comparison.
        ShowLastFile,
        /// Move the keyboard from the changed-file list into the diff.
        FocusDiff,
        /// Move the keyboard from the diff back to the changed-file list.
        FocusFileList,
        /// Compare the selected commit with its previous parent.
        SelectPreviousParent,
        /// Compare the selected commit with its next parent.
        SelectNextParent,
        /// Move the review outline to the previous group and show it.
        SelectPreviousGroup,
        /// Move the review outline to the next group and show it.
        SelectNextGroup,
        /// Move the review outline to the first group and show it.
        SelectFirstGroup,
        /// Move the review outline to the last group and show it.
        SelectLastGroup,
        /// Show the previous comparison or file the selected group names.
        ShowPreviousGroupMember,
        /// Show the next comparison or file the selected group names.
        ShowNextGroupMember,
        /// Move the history selection to the previous reference's tip.
        SelectPreviousRefTip,
        /// Move the history selection to the next reference's tip.
        SelectNextRefTip,
        /// Choose a folder in the system's dialog and open it as a repository.
        OpenRepository,
        /// Choose one of the repositories visited, or type a path.
        SwitchRepository,
        /// Ask for a pull request address and open it without a local clone.
        OpenPullRequest,
        /// Choose one of the repository's existing worktrees.
        ChooseWorktree,
        /// Inspect a local branch or cached remote-tracking ref.
        InspectRef,
        /// Check out an existing local branch in the active checkout.
        CheckoutBranch,
        /// Choose a target and a feature branch and review their aggregate change.
        CompareBranches,
        /// Switch a branch review between the merge base and tip to tip.
        ToggleBranchMode,
        /// Show or hide the commits or the description behind the review on screen.
        ToggleReviewContext,
        /// Read the next page of the open repository's history.
        LoadMoreHistory,
        /// Follow the displayed file across the repository's commits.
        FollowFile,
        /// Leave a followed file's history and restore the review position.
        ReturnToReview,
        /// Move the selected line of the diff to the line before it.
        SelectPreviousLine,
        /// Move the selected line of the diff to the line after it.
        SelectNextLine,
        /// Extend the selected lines of the diff up by one line.
        ExtendSelectionUp,
        /// Extend the selected lines of the diff down by one line.
        ExtendSelectionDown,
        /// Write a finding on the selected line of the diff.
        WriteLineFinding,
        /// Write a finding on the file the diff shows.
        WriteFileFinding,
        /// Go to the next finding of the draft, from the diff or the Findings tab.
        ShowNextFinding,
        /// Mark the selected file Reviewed and go to the next file that is not.
        MarkReviewedAndNext,
        /// Remove the Reviewed mark from the selected file.
        UnmarkReviewed,
        /// Select the next forge thread and show where it is.
        ShowNextThread,
        /// Replace the review with the newer revision a check found.
        UpdateReview,
        /// Open the review of the branch with new commits that was reviewed
        /// last, scoped to what is new.
        ReviewWhatsNew,
        /// Open Finish review: the panel that sends the findings ticked for
        /// GitHub, with a verdict, as a review.
        SubmitReview,
        /// Send the review the Finish review panel has prepared, once.
        SendReview,
        /// Choose Comment as the verdict of the review being finished.
        ChooseCommentVerdict,
        /// Choose Approve as the verdict of the review being finished.
        ChooseApproveVerdict,
        /// Choose Request changes as the verdict of the review being finished.
        ChooseRequestChangesVerdict,
        /// Close the Finish review panel, keeping the verdict, the summary and
        /// the ticks.
        CloseFinishReview,
    ]
);

/// The window title, also shown in the application's title band.
pub const APP_NAME: &str = "Proofread";

/// The window's comfortable opening size, in rems: 1260 by 675 px at the base
/// font.
pub const INITIAL_WINDOW_SIZE: Size<Rems> = size(rems(105.), rems(56.25));

/// The smallest window the workspace is designed for, in rems.
///
/// The theme's base font is also the application's zoom scale, so the window
/// minimum follows it: a zoomed interface needs more room before both pane
/// minima fit, and a window that did not grow with it would clip them. The
/// height has room for the title bar, whose height is fixed in pixels.
pub const MIN_WINDOW_SIZE: Size<Rems> = size(rems(57.), rems(35.));

/// Comfortable initial width of the repository sidebar: the boards' 232 px.
pub const SIDEBAR_INITIAL_WIDTH: Rems = rems(19.25);

/// The window width below which the repository view collapses its sidebar,
/// about 1100 px at the 12 px base font: the diff beside the commit list
/// needs the room more than the refs do. A review collapses it at any width.
pub const SIDEBAR_COLLAPSE_WIDTH: Rems = rems(91.5);

/// The narrowest sidebar that still reads its branch and worktree names.
///
/// With the list column's and the main area's minima it is what the minimum
/// window width is made of, so all three regions fit side by side.
pub const SIDEBAR_MIN_WIDTH: Rems = rems(11.);

/// Comfortable initial width of the list column: the boards' 340 px.
pub const HISTORY_INITIAL_WIDTH: Rems = rems(28.25);

/// The narrowest list column that still reads as a commit list.
pub const HISTORY_MIN_WIDTH: Rems = rems(22.);

/// The narrowest main area that still fits a side-by-side comparison.
pub const DETAIL_MIN_WIDTH: Rems = rems(22.);

/// The shortest height the comparison keeps when another region shares the
/// detail pane.
///
/// A plugin slot gives up its own height first; this is the floor that keeps
/// the commit's source, not just its metadata, on screen at the minimum window.
pub const DETAIL_COMPARISON_MIN_HEIGHT: Rems = rems(8.);

/// The share of the detail pane's body the comparison region keeps at least:
/// half of what is below the pane's heading.
pub const DETAIL_COMPARISON_SHARE: f32 = 0.5;

/// The key context in which the repository sidebar's navigation is bound.
const SIDEBAR_KEY_CONTEXT: &str = "ProofreadSidebar";

/// The key context in which history navigation is bound.
const HISTORY_KEY_CONTEXT: &str = "ProofreadHistory";

/// The key context of the Finish review panel, in which Esc closes it from
/// wherever the keyboard is in it, the summary field included.
const FINISH_KEY_CONTEXT: &str = "ProofreadFinish";

/// Where the diff's finding keys stand while the Finish review panel has the
/// keyboard: the panel is beside the diff, not inside it, so they are bound
/// here too, and are letters in the summary field.
const FINISH_SINGLE_KEYS: &str = "ProofreadFinish && !Input";

/// Where the workspace's single keys stand: anywhere in the window, but not
/// while a text field has the keyboard, so `s`, `1`, `2` and `3` typed in the
/// summary are letters and nothing else.
const WORKSPACE_SINGLE_KEYS: &str = "ProofreadWorkspace && !Input";

/// The narrowest Finish review panel that still reads a finding in full.
pub const FINISH_MIN_WIDTH: Rems = rems(22.);

/// Comfortable initial width of the Finish review panel: the boards' 540 px.
pub const FINISH_INITIAL_WIDTH: Rems = rems(45.);

/// The key context of the file filter's controls at the head of the file list.
const FILE_FILTER_KEY_CONTEXT: &str = "ProofreadFileFilter";

/// The key context of the list column's own controls (its tabs, its menu and
/// the buttons of the Findings, Threads and Commits views), where Enter presses
/// the focused button instead of moving into the diff.
const COLUMN_CONTROLS_KEY_CONTEXT: &str = "ProofreadColumnControls";

/// The key context in which the changed-file list's navigation is bound.
const FILES_KEY_CONTEXT: &str = "ProofreadFiles";

/// Where the changed-file list's single keys stand: in the list's pane, but not
/// while a text field inside it (the name filter) has the keyboard, so `[`, `n`
/// or `r` typed there are letters and nothing else. `Input` is the text field
/// component's own key context.
const FILES_SINGLE_KEYS: &str = "ProofreadFiles && !Input";

/// The narrowest diff that stays useful beside the list column of a review:
/// the line-number gutters and a line of about fifty columns of code at the
/// code font.
///
/// A review's list column keeps its place only while it can have its own
/// minimum, [`HISTORY_MIN_WIDTH`], and the diff this much beside it. Both are
/// rems, so the window width at which the column gives way, the sum of the two
/// plus what the sidebar takes, grows with the interface's zoom like every
/// other region.
pub const DIFF_USEFUL_WIDTH: Rems = rems(36.);

/// The narrowest main area whose diff bar holds a review's totals, its file,
/// its change steps, the Finding menu and both switches on one row; narrower,
/// the switches go into the bar's View menu.
pub const DIFF_BAR_FULL_WIDTH: Rems = rems(74.);

/// The same for a commit's diff bar, which also holds the file picker and the
/// file steps.
pub const COMMIT_BAR_FULL_WIDTH: Rems = rems(80.);

/// The key context in which review-outline navigation is bound.
const GROUPS_KEY_CONTEXT: &str = "ProofreadGroups";

/// The tallest the review outline grows before its own list scrolls.
///
/// The outline is navigation metadata: its groups, the selected one's
/// explanation, and the destination strip fit at the minimum window, and beyond
/// that its own list scrolls rather than pushing the commit list out of the
/// history pane.
pub const GROUPS_MAX_HEIGHT: Rems = rems(15.);

/// Resolve [`MIN_WINDOW_SIZE`] against the application's current base font.
pub fn min_window_size(cx: &App) -> Size<Pixels> {
    let rem = cx.theme().font_size;
    size(
        MIN_WINDOW_SIZE.width.to_pixels(rem),
        MIN_WINDOW_SIZE.height.to_pixels(rem),
    )
}

/// Initialize GPUI Kit's component facilities and theme, the script runtime's
/// base layer, and Proofread's keys.
///
/// Call this once, before opening a window.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    // Proofread's own light and dark themes, compact and neutral. The focus
    // ring is the text colour in both, so it contrasts with every surface.
    proofread_theme::install(cx);
    // The script runtime needs its base layer and style surface before a
    // plugin view can be instantiated.
    proofread_extensions::init(cx);
    // One command per action, reachable by pointer and keyboard. The keys are
    // contextual, so the Diff component keeps its own arrow, page and Home/End
    // bindings while the panes own the review commands.
    // Quitting asks every window to close through its own close guard, so the
    // rule that holds a close back for a finding still being typed holds here
    // too. It is an application command, so it is bound everywhere.
    cx.on_action(|_: &QuitProofread, cx| close_guard::request_close_of_every_window(cx));
    cx.on_action(|_: &OpenCommandPalette, cx| view::open_palette_in_active_window(cx));
    // Where the diff's single keys stand: in the diff's pane (its key context is
    // the reader's), but not while a text field inside it has the keyboard.
    let detail_single_keys = format!("{DETAIL_KEY_CONTEXT} && !Input");
    let detail_single_keys = Some(detail_single_keys.as_str());
    cx.bind_keys([
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-q"
            } else {
                "ctrl-q"
            },
            QuitProofread,
            None,
        ),
        KeyBinding::new("ctrl-b", ToggleSidebar, Some(WORKSPACE_KEY_CONTEXT)),
        // The palette is application-wide, not a workspace command: it opens from
        // inside a text field or a dialog too.
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        KeyBinding::new("up", SidebarPrevious, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("down", SidebarNext, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("home", SidebarFirst, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("end", SidebarLast, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("enter", SidebarChoose, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("space", SidebarChoose, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("right", SidebarExpand, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("left", SidebarCollapse, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("h", SidebarToggleEye, Some(SIDEBAR_KEY_CONTEXT)),
        // Enter reveals a sidebar row; its Review menu is the menu key's.
        KeyBinding::new("shift-f10", OpenReviewMenu, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("menu", OpenReviewMenu, Some(SIDEBAR_KEY_CONTEXT)),
        KeyBinding::new("up", SelectPreviousCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirstCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("end", SelectLastCommit, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-up", ExtendRangeUp, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-down", ExtendRangeDown, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("escape", ClearRange, Some(HISTORY_KEY_CONTEXT)),
        // The keyboard's way to a context menu is the menu key and Shift+F10;
        // Enter on a row opens the same menu, since a plain click only shows,
        // and on a range reviews it, as the range's summary offers.
        KeyBinding::new("enter", ReviewSelection, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("shift-f10", OpenReviewMenu, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("menu", OpenReviewMenu, Some(HISTORY_KEY_CONTEXT)),
        // The diff's single keys stand only where no text field has the keyboard:
        // a composer is inside the diff, and typed there they are letters.
        KeyBinding::new("[", ShowPreviousFile, detail_single_keys),
        KeyBinding::new("]", ShowNextFile, detail_single_keys),
        KeyBinding::new("p", ShowPreviousChange, detail_single_keys),
        KeyBinding::new("n", ShowNextChange, detail_single_keys),
        // The changed-file list is the navigator of a branch review: arrows move
        // through the files, and the diff's own file and change keys work from
        // it too, so the reviewer never has to remember which pane has focus.
        KeyBinding::new("up", ShowPreviousFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("down", ShowNextFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("home", ShowFirstFile, Some(FILES_KEY_CONTEXT)),
        KeyBinding::new("end", ShowLastFile, Some(FILES_KEY_CONTEXT)),
        // The list column holds a text field (the name filter), and a single
        // key must type in it: these bindings stand only where no text field
        // has the keyboard.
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
        // How the diff is read: `o` and `v` are single keys, so they stand only
        // where no text field has the keyboard.
        KeyBinding::new("o", SwitchFilesView, detail_single_keys),
        KeyBinding::new("v", SwitchDiffLayout, detail_single_keys),
        KeyBinding::new("o", SwitchFilesView, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("v", SwitchDiffLayout, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("ctrl-g", GoToFile, Some(WORKSPACE_KEY_CONTEXT)),
        // The selected line moves with the arrow keys while the diff has the
        // keyboard. The Kit's own bindings in its `Diff` context scroll instead
        // (and cannot step onto a removed line or into the next file); these are
        // bound after them in the same context, so they win. Inside a composer
        // the text field's own context is deeper and keeps the arrows.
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
        KeyBinding::new("ctrl-up", SelectPreviousRefTip, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("ctrl-down", SelectNextRefTip, Some(HISTORY_KEY_CONTEXT)),
        KeyBinding::new("ctrl-p", SelectPreviousParent, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-n", SelectNextParent, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-o", OpenRepository, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-shift-o",
            SwitchRepository,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new("ctrl-shift-p", OpenPullRequest, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-w", ChooseWorktree, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-b", InspectRef, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-c", CheckoutBranch, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-d", CompareBranches, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-shift-t",
            ToggleBranchMode,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "ctrl-shift-h",
            ToggleReviewContext,
            Some(WORKSPACE_KEY_CONTEXT),
        ),
        KeyBinding::new("ctrl-l", LoadMoreHistory, Some(WORKSPACE_KEY_CONTEXT)),
        // Writing a finding is a single key, so it stands only where no text
        // field has the keyboard: typed in a composer, `c` is a letter. A finding
        // on the whole change has no key; the Finding menu and the palette reach
        // it.
        KeyBinding::new("c", WriteLineFinding, detail_single_keys),
        KeyBinding::new("shift-c", WriteFileFinding, detail_single_keys),
        KeyBinding::new("c", WriteLineFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("shift-c", WriteFileFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("e", EditFinding, detail_single_keys),
        KeyBinding::new("e", EditFinding, Some(FILES_SINGLE_KEYS)),
        KeyBinding::new("c", WriteLineFinding, Some(FINISH_SINGLE_KEYS)),
        KeyBinding::new("shift-c", WriteFileFinding, Some(FINISH_SINGLE_KEYS)),
        KeyBinding::new("e", EditFinding, Some(FINISH_SINGLE_KEYS)),
        // The next finding is a single key too: it reads the draft through.
        KeyBinding::new("f", ShowNextFinding, detail_single_keys),
        KeyBinding::new("f", ShowNextFinding, Some(FILES_SINGLE_KEYS)),
        // `t` steps to the next forge thread, from the diff and from the list
        // column; typed in a text field it is a letter.
        KeyBinding::new("t", ShowNextThread, detail_single_keys),
        KeyBinding::new("t", ShowNextThread, Some(FILES_SINGLE_KEYS)),
        // Posting a reply is a different chord from reviewing it, so a second
        // press of the one cannot become the other.
        KeyBinding::new(
            "ctrl-shift-enter",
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
        KeyBinding::new("ctrl-shift-enter", SendReview, Some(WORKSPACE_KEY_CONTEXT)),
        // Following a file is a workspace command because the file it acts on is
        // the one the detail pane shows, whichever pane owns focus.
        KeyBinding::new("ctrl-shift-f", FollowFile, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-r", ReturnToReview, Some(WORKSPACE_KEY_CONTEXT)),
        // Keeping up with a branch or pull request that moved is a workspace
        // command: it acts on the review on screen, whichever pane has focus.
        KeyBinding::new("ctrl-shift-u", UpdateReview, Some(WORKSPACE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-n", ReviewWhatsNew, Some(WORKSPACE_KEY_CONTEXT)),
    ]);
}

/// The production application: GPUI Kit's assets and explicit quit on close.
///
/// Quitting explicitly, rather than relying on the platform default, keeps the
/// process lifetime tied to [`launch`]'s last-window close handling.
pub fn application() -> Application {
    gpui_kit::application()
        .with_assets(assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
}

/// The production window being opened: it resolves to the window's handle and
/// the application view once the window is open.
///
/// The window opens on a later turn of the loop, and dropping the task cancels
/// the request, so a caller that needs neither value detaches it.
pub type Opening = Task<Result<(AnyWindowHandle, Entity<Proofread>)>>;

/// Open the production window.
///
/// This composition keeps no workspace state between runs; the packaged
/// application's [`launch`] supplies the standard per-user store, and
/// [`open_with_state`] supplies any other.
pub fn open(cx: &mut App) -> Opening {
    open_with(ExtensionSources::from_environment(), cx)
}

/// Open the production window with explicit extension sources.
///
/// The window, the view, and the extension host are the production ones; only
/// where plugins are discovered from and where their data lives is supplied by
/// the caller. A test and a packaged launch use the same composition, so the
/// approval flow exercised is the one Proofread ships.
pub fn open_with(sources: ExtensionSources, cx: &mut App) -> Opening {
    open_with_state(sources, None, cx)
}

/// Open the production window with an explicit workspace-state store.
///
/// `state` is the application-owned file a restart reads its recent
/// repositories, last active worktree, and history width from, and replaces as
/// the reviewer navigates. The desktop bootstrap supplies the standard per-user
/// location; an embedded library that wants no persistence passes `None`, and a
/// restart test supplies a temporary location. Either way the window, the
/// navigation paths, and the ownership rules are the production ones.
pub fn open_with_state(
    sources: ExtensionSources,
    state: Option<StateStore>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, None, ssh_connector(), cx)
}

/// Open the production window on the repository at `repository`, as
/// `proofread <path>` does.
///
/// The folder is opened in place of the review the last run left on screen;
/// the rest of `state` (drafts, recent repositories, widths) is read as
/// [`open_with_state`] reads it. A folder that is not a repository opens the
/// repository picker, which says why.
pub fn open_with_repository(
    sources: ExtensionSources,
    state: Option<StateStore>,
    repository: PathBuf,
    cx: &mut App,
) -> Opening {
    let repository = RepositoryLocation::Local(repository);
    open_window(sources, state, false, Some(repository), ssh_connector(), cx)
}

/// Open the production window as [`open_with_state`] does, reaching other
/// hosts through `connector`: a restart brings back a review on another host
/// through it.
///
/// A seam for tests, which pass a connector that runs the helper in process;
/// the product passes the system's `ssh` through [`launch`].
pub fn open_with_connector(
    sources: ExtensionSources,
    state: Option<StateStore>,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, None, connector, cx)
}

/// Open the production window on the repository at `location`, reaching other
/// hosts through `connector`, as `proofread ssh://<host>/<path>` does through
/// the system's `ssh`.
///
/// A seam for tests, like [`open_with_connector`].
pub fn open_with_location(
    sources: ExtensionSources,
    state: Option<StateStore>,
    location: RepositoryLocation,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    open_window(sources, state, false, Some(location), connector, cx)
}

/// Launch Proofread: initialize the layers, open the window, and quit when the
/// last window closes.
///
/// `repository` is the repository named on the command line, if any, on this
/// machine or another host: it is opened in place of the review the last run
/// left on screen.
pub fn launch(repository: Option<RepositoryLocation>, cx: &mut App) {
    init(cx);

    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    // The packaged application remembers the reviewer's recent repositories,
    // last active worktree, and history width in the standard per-user state
    // directory, outside every repository.
    let sources = ExtensionSources::from_environment();
    let opening = match StateStore::from_environment() {
        Some(store) => open_window(sources, Some(store), false, repository, ssh_connector(), cx),
        None => open_window(sources, None, true, repository, ssh_connector(), cx),
    };
    cx.spawn(async move |_| {
        opening.await.expect("failed to open the Proofread window");
    })
    .detach();
}

/// Open the production window on a host that names no per-user state
/// directory.
///
/// Nothing is written anywhere, and the window says so in its title band, so a
/// reviewer is never left believing drafts, coverage or replies are being
/// kept. [`launch`] uses it when [`StateStore::from_environment`] finds no
/// location.
pub fn open_without_state_directory(sources: ExtensionSources, cx: &mut App) -> Opening {
    open_window(sources, None, true, None, ssh_connector(), cx)
}

/// The product's way to other hosts: the system's `ssh`.
pub(crate) fn ssh_connector() -> Arc<dyn Connector> {
    Arc::new(SshConnector::from_environment())
}

/// The one place the production window is opened. A window without a state
/// directory is marked before it first draws, so its title band says so from
/// the first frame.
fn open_window(
    sources: ExtensionSources,
    state: Option<StateStore>,
    state_unavailable: bool,
    repository: Option<RepositoryLocation>,
    connector: Arc<dyn Connector>,
    cx: &mut App,
) -> Opening {
    let options = window_options(cx);
    let remote_hosts = Arc::new(RemoteHosts::new(connector));
    gpui_kit::open_window(options, cx, move |window, cx| {
        proofread_theme::follow_system(window, cx);
        cx.new(|cx| {
            let mut view = Proofread::with_sources_and_state(
                sources,
                state,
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

/// The production window: identity, initial size, minimum size, and title.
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
        app_id: Some("dev.proofread.Proofread".into()),
        ..Default::default()
    }
}
