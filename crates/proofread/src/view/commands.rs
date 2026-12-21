use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::{
    Action, AnyElement, AnyWindowHandle, App, ClickEvent, Context, Global, InteractiveElement,
    IntoElement, Keystroke, ParentElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
};

use super::settings_declared::declared_setting;
use super::settings_files::{FILES, FILES_NAME};
use super::settings_keyboard::KEYBOARD;
use super::settings_managed::{MANAGED, managed_page};
use super::settings_pages::SETTINGS;
use super::settings_plugins::{PLUGINS, plugin_setting};
use super::{ActiveSource, PickerKind, Proofread, SourceKind};
use crate::OpenCommandPalette;
use crate::close_guard;
use crate::preferences::Zoom;
use proofread_comparison::ReviewPreset;
use proofread_keys::bound_key;
use proofread_ui_reader::WORKSPACE_KEY_CONTEXT;

pub(super) struct CommandDef {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    action: Option<fn() -> Box<dyn Action>>,
    unavailable: fn(&Proofread, &App) -> Option<String>,
    run: fn(&mut Proofread, &mut Window, &mut Context<Proofread>),
}

#[derive(Clone)]
pub(super) enum CommandTarget {
    Registered(&'static str),
    Source(SourceKind),
    ConnectAccount(String),
    Setting(&'static str),
    Plugin(String),
    PluginSetting(String, String),
}

#[derive(Clone)]
pub(super) struct CommandChoice {
    pub(super) target: CommandTarget,
    pub(super) key: Option<Keystroke>,
    pub(super) unavailable: Option<String>,
    pub(super) current: bool,
}

impl CommandChoice {
    pub(super) fn key_text(&self) -> Option<String> {
        self.key.as_ref().map(Kbd::format)
    }
}

impl CommandDef {
    pub(super) fn bound_action(&self) -> Option<Box<dyn Action>> {
        self.action.map(|action| action())
    }
}

macro_rules! action_of {
    () => {
        None
    };
    ($action:ident) => {
        Some(|| Box::new(crate::$action) as Box<dyn Action>)
    };
    ($action:ident external) => {
        Some(|| Box::new(crate::$action) as Box<dyn Action>)
    };
}

macro_rules! bind_action {
    ($element:ident, $cx:ident, $id:literal,) => {};
    ($element:ident, $cx:ident, $id:literal, $action:ident external) => {};
    ($element:ident, $cx:ident, $id:literal, $action:ident) => {
        $element = $element.on_action($cx.listener(
            |this: &mut Proofread, _: &crate::$action, window, cx| {
                this.run_command($id, window, cx)
            },
        ));
    };
}

macro_rules! commands {
    ($(
        $(#[$meta:meta])*
        $id:literal, $name:literal, [$($spec:tt)*], $unavailable:expr, $run:expr;
    )+) => {
        pub(super) const COMMANDS: &[CommandDef] = &[$(
            $(#[$meta])*
            CommandDef {
                id: $id,
                name: $name,
                action: action_of!($($spec)*),
                unavailable: $unavailable,
                run: $run,
            },
        )+];

        pub(super) fn bind_command_keys<E: InteractiveElement>(
            mut element: E,
            cx: &mut Context<Proofread>,
        ) -> E {
            $(
                $(#[$meta])*
                bind_action!(element, cx, $id, $($spec)*);
            )+
            element
        }
    };
}

fn ready(_: &Proofread, _: &App) -> Option<String> {
    None
}

fn smaller_than_the_largest(_: &Proofread, cx: &App) -> Option<String> {
    proofread_theme::larger_zoom(cx).is_none().then(|| {
        format!(
            "The interface is at its largest, {}%.",
            proofread_theme::zoom(cx)
        )
    })
}

fn larger_than_the_smallest(_: &Proofread, cx: &App) -> Option<String> {
    proofread_theme::smaller_zoom(cx).is_none().then(|| {
        format!(
            "The interface is at its smallest, {}%.",
            proofread_theme::zoom(cx)
        )
    })
}

fn zoomed(_: &Proofread, cx: &App) -> Option<String> {
    (proofread_theme::zoom(cx) == proofread_theme::NORMAL_ZOOM)
        .then(|| "The interface is at its normal size.".to_owned())
}

fn needs_repository(this: &Proofread, cx: &App) -> Option<String> {
    this.local
        .read(cx)
        .summary()
        .is_none()
        .then(|| "Open a repository first.".to_owned())
}

fn needs_a_comparison(this: &Proofread, cx: &App) -> Option<String> {
    this.detail
        .read(cx)
        .comparison()
        .is_none()
        .then(|| "Choose a commit or open a review first.".to_owned())
}

fn needs_commits_to_list(this: &Proofread, cx: &App) -> Option<String> {
    if this.reviewing_uncommitted() {
        return Some("Uncommitted changes have no commits or description.".to_owned());
    }
    needs_a_comparison(this, cx)
}

fn needs_a_review_to_read(this: &Proofread, cx: &App) -> Option<String> {
    (!this.files_navigator(cx) && !this.reading_a_commit()).then(|| {
        "Open a commit or a review first: the sample's files are always in one scroll.".to_owned()
    })
}

fn needs_files(this: &Proofread, cx: &App) -> Option<String> {
    this.detail
        .read(cx)
        .file_entries()
        .is_empty()
        .then(|| "The comparison on screen has no changed files.".to_owned())
}

fn needs_a_draft(this: &Proofread, _: &App) -> Option<String> {
    this.review.findings.scope().is_none().then(|| {
        if this.shown_uncommitted().is_some() {
            "Start a review of these changes first: Review uncommitted changes.".to_owned()
        } else {
            "Findings belong to a branch review or a pull request.".to_owned()
        }
    })
}

fn needs_a_line_finding_open(this: &Proofread, cx: &App) -> Option<String> {
    this.suggestion_lines(cx).is_empty().then(|| {
        "A suggestion needs a finding open on a line of the new side: select one and press c."
            .to_owned()
    })
}

fn there_is_a_discussion(this: &Proofread, cx: &App) -> Option<String> {
    this.threads_state(cx).is_none().then(|| {
        "A branch review and a commit have no threads: they come from a pull request.".to_owned()
    })
}

fn there_are_threads(this: &Proofread, cx: &App) -> Option<String> {
    this.threads_unavailable(cx)
}

fn needs_a_branch_review(this: &Proofread, _: &App) -> Option<String> {
    if this.reviewing_uncommitted() {
        return Some("Uncommitted changes are compared with HEAD only.".to_owned());
    }
    this.review
        .branch
        .is_none()
        .then(|| "Compare two branches first.".to_owned())
}

fn check_out(this: &Proofread, cx: &App) -> Option<String> {
    needs_repository(this, cx)
        .or_else(|| {
            this.local
                .read(cx)
                .host()
                .is_remote()
                .then(|| crate::host::CHECKOUT_NOT_REMOTE.to_owned())
        })
        .or_else(|| {
            this.local
                .read(cx)
                .checkout_in_flight()
                .then(|| "A check out is already running.".to_owned())
        })
}

fn fetch_unavailable(this: &Proofread, cx: &App) -> Option<String> {
    needs_repository(this, cx).or_else(|| {
        this.local
            .read(cx)
            .fetch_in_flight()
            .then(|| "A fetch is already running.".to_owned())
    })
}

fn sample_is_open(this: &Proofread, _: &App) -> Option<String> {
    (this.active == Some(ActiveSource::Sample))
        .then(|| "The sample review is already open.".to_owned())
}

pub(super) fn follow_file(this: &Proofread, cx: &App) -> Option<String> {
    if this.active != Some(ActiveSource::Local) {
        return Some("Choose a commit of an open repository first.".to_owned());
    }
    if this.follow.is_some() {
        return Some("A file's history is already open; return to the review first.".to_owned());
    }
    if this.review.branch.is_some() {
        return Some("A branch review has no commit to follow a file through.".to_owned());
    }
    if this.shown_uncommitted().is_some() {
        return Some("Uncommitted changes have no commit to follow a file from.".to_owned());
    }
    this.detail
        .read(cx)
        .selected_file_path()
        .is_none()
        .then(|| "Choose a file first.".to_owned())
}

pub(super) fn open_in_editor(this: &Proofread, cx: &App) -> Option<String> {
    needs_files(this, cx).or_else(|| this.editor_unavailable(cx))
}

fn a_name_to_look_up(this: &Proofread, cx: &App) -> Option<String> {
    this.names_unavailable(cx)
}

fn a_place_behind(this: &Proofread, _: &App) -> Option<String> {
    (!this.code.trail.has_behind()).then(|| "There is no earlier place to go back to.".to_owned())
}

fn a_place_ahead(this: &Proofread, _: &App) -> Option<String> {
    (!this.code.trail.has_ahead()).then(|| "There is no later place to go forward to.".to_owned())
}

fn history_to_leave(this: &Proofread, _: &App) -> Option<String> {
    this.follow
        .is_none()
        .then(|| "No file's history is open.".to_owned())
}

fn history_to_search(this: &Proofread, cx: &App) -> Option<String> {
    (!this.history_is_searchable(cx))
        .then(|| "Show the history of an open repository first.".to_owned())
}

fn more_history(this: &Proofread, _: &App) -> Option<String> {
    (this.active != Some(ActiveSource::Local)).then(|| "Open a repository first.".to_owned())
}

fn submit(this: &Proofread, _: &App) -> Option<String> {
    this.review
        .findings
        .draft()
        .is_none()
        .then(|| "Open a pull request or compare two branches first.".to_owned())
}

fn finish_open_reason(this: &Proofread, cx: &App) -> Option<String> {
    this.finish_is_closed_reason(cx)
}

fn send_unavailable(this: &Proofread, cx: &App) -> Option<String> {
    this.send_unavailable(cx)
}

fn publications(this: &Proofread, _: &App) -> Option<String> {
    (!this.is_forge_review() || this.review.findings.draft().is_none())
        .then(|| "The publication history belongs to a pull request.".to_owned())
}

fn update_review(this: &Proofread, cx: &App) -> Option<String> {
    if this.shown_uncommitted().is_some() {
        return this.uncommitted_update_unavailable(cx);
    }
    match this.review.revisions.behind() {
        None => Some("This review is up to date.".to_owned()),
        Some(behind) if !behind.is_updatable() => Some(
            "A branch of this review was deleted, so there is nothing to update to.".to_owned(),
        ),
        Some(_) => None,
    }
}

pub(super) fn update_review_unavailable(this: &Proofread, cx: &App) -> Option<String> {
    update_review(this, cx)
}

fn whats_new(this: &Proofread, cx: &App) -> Option<String> {
    this.newest_updated_branch(cx)
        .is_none()
        .then(|| "No branch has new commits since a review of it that holds work.".to_owned())
}

fn check_for_revisions(this: &Proofread, cx: &App) -> Option<String> {
    if let Some(title) = this.revision_check_unsupported_by(cx) {
        return Some(format!(
            "{title} cannot say whether this pull request moved, so Proofread cannot check for a \
             newer revision."
        ));
    }
    (!this.reviewing_a_moving_source(cx))
        .then(|| "Only a branch review or a pull request can have newer revisions.".to_owned())
}

fn finding_actions(this: &Proofread, cx: &App) -> Option<String> {
    if this.finding_action_offers(cx).is_empty() {
        return Some("No loaded plugin provides a finding action.".to_owned());
    }
    this.review
        .findings
        .draft()
        .is_none_or(|draft| draft.findings().is_empty())
        .then(|| "Write a finding first.".to_owned())
}

fn file_filters(this: &Proofread, cx: &App) -> Option<String> {
    (this.file_filters_offered(cx).is_empty() && this.review.file_filter.active.is_none())
        .then(|| "No loaded plugin provides a file filter.".to_owned())
}

fn coverage_is_on(this: &Proofread, _: &App) -> Option<String> {
    if !this.review.coverage.mode().is_shown() {
        return Some("Coverage is off in your preferences.".to_owned());
    }
    (!this.review.coverage.has_review())
        .then(|| "Open a branch review or a pull request first.".to_owned())
}

fn needs_a_waiting_list(this: &Proofread, cx: &App) -> Option<String> {
    this.waiting_unavailable(cx)
}

fn in_a_review_beside_a_repository(this: &Proofread, cx: &App) -> Option<String> {
    if !this.reviewing(cx) {
        return Some("No review is on screen.".to_owned());
    }
    this.local
        .read(cx)
        .summary()
        .is_none()
        .then(|| "No repository is open to go back to.".to_owned())
}

fn continues_a_review(this: &Proofread, cx: &App) -> Option<String> {
    this.continuing_review(cx)
        .is_none()
        .then(|| "The selected commit is not on a branch with a review in progress.".to_owned())
}

pub(super) fn needs_a_selected_commit(this: &Proofread, _: &App) -> Option<String> {
    if this.shown_uncommitted().is_some() {
        return Some("Uncommitted changes are reviewed with their own command.".to_owned());
    }
    if this.active == Some(ActiveSource::Local)
        && (!this.reading_a_commit() || this.follow.is_some())
    {
        return Some("The repository's history is not on screen.".to_owned());
    }
    (!this.reading_a_commit() || this.selected.is_none() || this.local_description.is_none())
        .then(|| "Select a commit in the history first.".to_owned())
}

fn uncommitted_to_review(this: &Proofread, cx: &App) -> Option<String> {
    needs_repository(this, cx).or_else(|| this.review_uncommitted_unavailable(cx))
}

fn preset_new_since(this: &Proofread, cx: &App) -> Option<String> {
    this.review_preset_unavailable(ReviewPreset::Since, cx)
}

fn preset_whole_branch(this: &Proofread, cx: &App) -> Option<String> {
    this.review_preset_unavailable(ReviewPreset::Branch, cx)
}

fn preset_this_commit(this: &Proofread, cx: &App) -> Option<String> {
    this.review_preset_unavailable(ReviewPreset::Commit, cx)
}

fn preset_selected_commits(this: &Proofread, cx: &App) -> Option<String> {
    this.review_preset_unavailable(ReviewPreset::Range, cx)
}

commands! {
    #[cfg(target_os = "macos")]
    "new-window", "New window", [NewProofreadWindow external], ready,
        |_, _, cx| crate::open_user_window(None, None, cx);
    #[cfg(target_os = "macos")]
    "close-window", "Close window", [CloseWindow], ready,
        |_, window, cx| close_guard::request_close_of(window.window_handle(), cx);
    "open-repository", "Open repository…", [OpenRepository], ready,
        |this, window, cx| this.browse_for_repository(window, cx);
    "switch-repository", "Switch repository…", [SwitchRepository], ready,
        |this, window, cx| this.open_picker(PickerKind::Repository, window, cx);
    "review-pull-request", "Review pull request…", [OpenPullRequest], ready,
        |this, window, cx| this.open_pull_request_picker(window, cx);
    "compare-branches", "Compare branches…", [CompareBranches], ready,
        |this, window, cx| this.begin_branch_choice(window, cx);
    "check-out-branch", "Check out branch…", [CheckoutBranch], check_out,
        |this, window, cx| {
            if this.local.read(cx).host().is_remote() {
                this.local.update(cx, |local, cx| {
                    local.refuse_remote_checkout(cx);
                });
            } else if this.local.read(cx).summary().is_some() {
                this.open_picker(PickerKind::Checkout, window, cx);
            }
        };
    "fetch-repository", "Fetch remotes", [FetchRepository], fetch_unavailable,
        |this, _, cx| this.fetch_repository(None, cx);
    "go-to-file", "Go to file…", [GoToFile], needs_files,
        |this, window, cx| this.open_file_picker(window, cx);
    "choose-worktree", "Choose worktree…", [ChooseWorktree], needs_repository,
        |this, window, cx| this.open_picker(PickerKind::Worktree, window, cx);
    "inspect-ref", "Inspect ref…", [InspectRef], needs_repository,
        |this, window, cx| this.open_picker(PickerKind::Ref, window, cx);
    "toggle-sidebar", "Show or hide the repository sidebar", [ToggleSidebar], ready,
        |this, window, cx| this.toggle_sidebar(window, cx);
    "open-sample", "Open sample review", [], sample_is_open,
        |this, window, cx| this.open_sample(window, cx);
    "plugins", "Plugins…", [], ready,
        |this, window, cx| this.open_settings(Some(PLUGINS.into()), window, cx);
    "settings", "Settings…", [OpenSettings external], ready,
        |this, window, cx| this.open_settings(None, window, cx);
    "keyboard-shortcuts", "Keyboard shortcuts…", [ShowShortcuts], ready,
        |this, window, cx| this.open_settings(Some(KEYBOARD.into()), window, cx);
    "refresh-waiting", "Refresh what is waiting for your review", [], needs_a_waiting_list,
        |this, _, cx| this.refresh_waiting(cx);
    "switch-review", "Switch review…", [SwitchReview], ready,
        |this, window, cx| this.open_picker(PickerKind::Reviews, window, cx);
    "back-to-repository", "Back to the repository", [], in_a_review_beside_a_repository,
        |this, window, cx| this.back_to_repository(window, cx);
    "review-selected-commit", "Review the selected commit…", [ReviewSelection external], needs_a_selected_commit,
        |this, window, cx| this.open_review_menu(window, cx);
    "review-uncommitted", "Review uncommitted changes", [], uncommitted_to_review,
        |this, window, cx| this.review_uncommitted(window, cx);
    "review-new-since", "Review: new since last review", [], preset_new_since,
        |this, window, cx| this.run_review_preset(ReviewPreset::Since, window, cx);
    "review-whole-branch", "Review: whole branch", [], preset_whole_branch,
        |this, window, cx| this.run_review_preset(ReviewPreset::Branch, window, cx);
    "review-this-commit-only", "Review: this commit only", [], preset_this_commit,
        |this, window, cx| this.run_review_preset(ReviewPreset::Commit, window, cx);
    "review-selected-commits", "Review: the selected commits", [], preset_selected_commits,
        |this, window, cx| this.run_review_preset(ReviewPreset::Range, window, cx);
    "continue-review", "Continue the review of this commit's branch", [], continues_a_review,
        |this, window, cx| this.continue_review(window, cx);
    "load-more-history", "Load more history", [LoadMoreHistory], more_history,
        |this, _, cx| {
            if this.active == Some(ActiveSource::Local) {
                this.local.update(cx, |local, cx| local.load_more(cx));
            }
        };
    "search-history", "Search commits", [SearchHistory], history_to_search,
        |this, window, cx| this.focus_history_search(window, cx);
    "follow-file", "Follow the file through history", [FollowFile], follow_file,
        |this, window, cx| this.follow_file(None, window, cx);
    "open-in-editor", "Open the file in your editor", [OpenInEditor], open_in_editor,
        |this, window, cx| this.open_in_editor(window, cx);
    "return-to-review", "Return to the review", [ReturnToReview], history_to_leave,
        |this, _, cx| this.return_to_review(cx);
    "previous-parent", "Compare with the previous parent", [SelectPreviousParent], needs_a_comparison,
        |this, _, cx| this.step_parent(-1, cx);
    "next-parent", "Compare with the next parent", [SelectNextParent], needs_a_comparison,
        |this, _, cx| this.step_parent(1, cx);
    "next-file", "Next file", [ShowNextFile], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.show_next_file(cx));
    "previous-file", "Previous file", [ShowPreviousFile], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.show_previous_file(cx));
    "next-change", "Next change", [ShowNextChange], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.show_next_change(cx));
    "previous-change", "Previous change", [ShowPreviousChange], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.show_previous_change(cx));
    "switch-files-view", "Switch between every file in one scroll and one file at a time", [SwitchFilesView], needs_a_review_to_read,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.switch_files_view(cx));
    "switch-diff-layout", "Switch the diff between unified and split", [SwitchDiffLayout], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.switch_diff_layout(cx));
    "switch-whitespace", "Show or hide whitespace changes", [SwitchWhitespace], needs_a_comparison,
        |this, _, cx| this.detail.update(cx, |detail, cx| detail.switch_whitespace(cx));
    "mark-reviewed", "Mark the file Reviewed and go to the next", [MarkReviewedAndNext], coverage_is_on,
        |this, _, cx| this.mark_reviewed_and_next(cx);
    "unreview", "Remove the Reviewed mark from the file", [UnmarkReviewed], coverage_is_on,
        |this, _, cx| this.unmark_reviewed(cx);
    "switch-branch-comparison", "Switch the branch comparison between merge base and tip to tip", [ToggleBranchMode], needs_a_branch_review,
        |this, _, cx| this.toggle_branch_mode(cx);
    "show-review-context", "Show or hide the review's commits and description", [ToggleReviewContext], needs_commits_to_list,
        |this, window, cx| this.toggle_review_context(window, cx);
    "select-previous-line", "Select the previous line", [SelectPreviousLine], needs_a_comparison,
        |this, window, cx| this.detail.update(cx, |detail, cx| detail.move_selected_line(-1, false, window, cx));
    "select-next-line", "Select the next line", [SelectNextLine], needs_a_comparison,
        |this, window, cx| this.detail.update(cx, |detail, cx| detail.move_selected_line(1, false, window, cx));
    "extend-selection-up", "Extend the selected lines up", [ExtendSelectionUp], needs_a_comparison,
        |this, window, cx| this.detail.update(cx, |detail, cx| detail.move_selected_line(-1, true, window, cx));
    "extend-selection-down", "Extend the selected lines down", [ExtendSelectionDown], needs_a_comparison,
        |this, window, cx| this.detail.update(cx, |detail, cx| detail.move_selected_line(1, true, window, cx));
    "go-to-definition", "Go to definition", [ShowDefinition], a_name_to_look_up,
        |this, window, cx| this.ask_at_hand(false, window, cx);
    "show-uses", "Show uses", [ShowUses], a_name_to_look_up,
        |this, window, cx| this.ask_at_hand(true, window, cx);
    "go-back", "Go back", [GoBack], a_place_behind,
        |this, window, cx| this.go_back(window, cx);
    "go-forward", "Go forward", [GoForward], a_place_ahead,
        |this, window, cx| this.go_forward(window, cx);
    "write-line-finding", "Write a finding on the selected line", [WriteLineFinding], needs_a_draft,
        |this, window, cx| this.write_on_line(None, window, cx);
    "write-file-finding", "Write a finding on the file", [WriteFileFinding], needs_a_draft,
        |this, window, cx| this.write_on_file(window, cx);
    "edit-finding", "Edit the finding on the selected line", [EditFinding], needs_a_draft,
        |this, window, cx| this.edit_finding_under_cursor(window, cx);
    "write-comparison-finding", "Write a finding on the whole change", [], needs_a_draft,
        |this, window, cx| this.write_on_comparison(window, cx);
    "suggest-change", "Suggest change: copy the line into the finding", [], needs_a_line_finding_open,
        |this, window, cx| this.suggest_change(window, cx);
    "next-finding", "Go to the next finding", [ShowNextFinding], needs_a_draft,
        |this, window, cx| this.step_finding(window, cx);
    "finding-action", "Run a plugin's action on a finding…", [], finding_actions,
        |this, window, cx| this.open_finding_action_picker(window, cx);
    "filter-files", "Filter the changed files…", [], file_filters,
        |this, window, cx| this.open_file_filter_picker(window, cx);
    "run-analyzer", "Run an analyzer…", [], needs_a_draft,
        |this, window, cx| this.open_plugin_runs(window, cx);
    "plugin-runs", "Plugin runs…", [], needs_a_draft,
        |this, window, cx| this.open_plugin_runs(window, cx);
    "next-thread", "Next thread", [ShowNextThread], there_are_threads,
        |this, window, cx| this.step_thread(window, cx);
    "reply-to-thread", "Reply to thread…", [], there_are_threads,
        |this, window, cx| this.reply_to_thread(None, window, cx);
    "refresh-discussion", "Refresh threads", [], there_is_a_discussion,
        |this, _, cx| this.refresh_discussion(cx);
    "update-review", "Update review…", [UpdateReview], update_review,
        |this, _, cx| this.update_review(cx);
    "review-whats-new", "Review what's new", [ReviewWhatsNew], whats_new,
        |this, window, cx| {
            if let Some(branch) = this.newest_updated_branch(cx) {
                this.review_whats_new_of(&branch, window, cx);
            }
        };
    "check-for-revisions", "Check for a newer revision", [], check_for_revisions,
        |this, _, cx| this.check_for_revisions(true, cx);
    "submit-review", "Finish review…", [SubmitReview], submit,
        |this, window, cx| this.open_submission(window, cx);
    "verdict-comment", "Verdict: Comment", [ChooseCommentVerdict], finish_open_reason,
        |this, _, cx| this.choose_verdict(proofread_review::Verdict::Comment, cx);
    "verdict-approve", "Verdict: Approve", [ChooseApproveVerdict], finish_open_reason,
        |this, _, cx| this.choose_verdict(proofread_review::Verdict::Approve, cx);
    "verdict-request-changes", "Verdict: Request changes", [ChooseRequestChangesVerdict], finish_open_reason,
        |this, _, cx| this.choose_verdict(proofread_review::Verdict::RequestChanges, cx);
    "send-review", "Send the review", [SendReview], send_unavailable,
        |this, _, cx| this.send_review(cx);
    "publication-history", "Show what was sent to GitHub", [], publications,
        |this, window, cx| this.open_finish_history(window, cx);
    "handoff", "Agent handoff…", [], needs_a_draft,
        |this, window, cx| this.open_handoff(window, cx);
    #[cfg(target_os = "macos")]
    "minimize-window", "Minimize window", [MinimizeWindow], ready,
        |_, window, _| window.minimize_window();
    #[cfg(target_os = "macos")]
    "zoom-window", "Zoom window", [ZoomWindow], ready,
        |_, window, _| window.zoom_window();
    #[cfg(target_os = "macos")]
    "toggle-full-screen", "Toggle full screen", [ToggleFullScreen], ready,
        |_, window, _| window.toggle_fullscreen();
    "zoom-in", "Zoom in", [ZoomIn external], smaller_than_the_largest,
        |this, _, cx| this.zoom(Zoom::In, cx);
    "zoom-out", "Zoom out", [ZoomOut external], larger_than_the_smallest,
        |this, _, cx| this.zoom(Zoom::Out, cx);
    "reset-zoom", "Reset zoom", [ResetZoom external], zoomed,
        |this, _, cx| this.zoom(Zoom::Reset, cx);
    // A debugging aid: GPUI compiles the inspector into debug builds only. Its
    // key is the Kit's, bound there.
    #[cfg(debug_assertions)]
    "toggle-inspector", "Toggle inspector", [ToggleInspector external], ready,
        |_, window, cx| window.toggle_inspector(cx);
    "quit", "Quit Proofread", [QuitProofread external], ready,
        |_, _, cx| close_guard::request_quit(cx);
}

const IN_A_REVIEW: [&str; 8] = [
    "write-line-finding",
    "write-file-finding",
    "write-comparison-finding",
    "mark-reviewed",
    "unreview",
    "next-finding",
    "submit-review",
    "update-review",
];

#[derive(Default)]
struct OpenViews(Vec<(AnyWindowHandle, WeakEntity<Proofread>)>);

impl Global for OpenViews {}

pub(super) fn register_view(window: &Window, cx: &mut Context<Proofread>) {
    let opened = (window.window_handle(), cx.weak_entity());
    let views = cx.default_global::<OpenViews>();
    views.0.retain(|(_, view)| view.upgrade().is_some());
    views.0.push(opened);
}

/// For an application-wide key: it must work from inside a dialog, and in the
/// moment after a dialog closes when nothing holds the keyboard yet. It runs as
/// soon as the key's own turn is over.
fn in_active_view(
    cx: &mut App,
    run: impl FnOnce(&mut Proofread, &mut Window, &mut Context<Proofread>) + 'static,
) {
    let Some(views) = cx.try_global::<OpenViews>() else {
        return;
    };
    let active = cx.active_window();
    let target = views
        .0
        .iter()
        .find(|(handle, _)| Some(*handle) == active)
        .or_else(|| (views.0.len() == 1).then(|| &views.0[0]))
        .cloned();
    let Some((handle, view)) = target else {
        return;
    };
    cx.defer(move |cx| {
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| run(view, window, cx)).ok();
            })
            .ok();
    });
}

/// Inside the workspace (a text field included) the workspace's own handler
/// answers the key first, in the keypress; this one runs for the rest.
pub(crate) fn open_palette_in_active_window(cx: &mut App) {
    in_active_view(cx, Proofread::open_command_palette);
}

pub(crate) fn open_settings_in_active_window(cx: &mut App) {
    in_active_view(cx, |view, window, cx| view.open_settings(None, window, cx));
}

pub(crate) fn zoom_active_window(zoom: Zoom, cx: &mut App) {
    in_active_view(cx, move |view, _, cx| view.zoom(zoom, cx));
}

impl Proofread {
    pub(super) fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let command = COMMANDS.iter().find(|command| command.id == id);
        debug_assert!(command.is_some(), "no command is registered as {id:?}");
        if let Some(command) = command {
            (command.run)(self, window, cx);
        }
    }

    pub(super) fn render_commands_control(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let room = |least: f32| {
            window.viewport_size().width
                >= proofread_theme::at_base(least).to_pixels(window.rem_size())
        };
        let show_key = room(780.);
        let key = bound_key(&OpenCommandPalette, cx).filter(|_| show_key);
        Button::new("proofread-commands")
            .ghost()
            .flex_shrink_0()
            .icon(Icon::new(IconName::Search))
            .accessibility_label("Commands")
            .when(room(420.), |button| button.label("Commands"))
            .when_some(key, |button, key| {
                button.child(div().ml_1().child(Kbd::new(key)))
            })
            .tooltip_with_action(
                "Every command, by name",
                &OpenCommandPalette,
                Some(WORKSPACE_KEY_CONTEXT),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_command_palette(window, cx);
            }))
            .into_any_element()
    }

    fn zoom(&self, zoom: Zoom, cx: &mut Context<Self>) {
        self.preferences
            .update(cx, |preferences, cx| preferences.zoom(zoom, cx));
    }

    pub(super) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.kind == PickerKind::Commands)
        {
            return;
        }
        self.open_picker(PickerKind::Commands, window, cx);
    }

    pub(super) fn command_choices(&self, cx: &App) -> Vec<(String, CommandChoice)> {
        let mut choices = self.every_command(cx);
        if self.review.findings.draft().is_some() {
            // A stable sort: the rest keeps the order it has everywhere.
            choices.sort_by_key(|(_, choice)| match choice.target {
                CommandTarget::Registered(id) if choice.unavailable.is_none() => IN_A_REVIEW
                    .iter()
                    .position(|first| *first == id)
                    .unwrap_or(IN_A_REVIEW.len()),
                _ => IN_A_REVIEW.len(),
            });
        }
        choices.sort_by_key(|(_, choice)| choice.unavailable.is_some());
        choices
    }

    fn every_command(&self, cx: &App) -> Vec<(String, CommandChoice)> {
        let mut choices: Vec<(String, CommandChoice)> = COMMANDS
            .iter()
            .map(|command| {
                (
                    command.name.to_owned(),
                    CommandChoice {
                        target: CommandTarget::Registered(command.id),
                        key: command
                            .action
                            .and_then(|action| bound_key(action().as_ref(), cx)),
                        unavailable: (command.unavailable)(self, cx),
                        current: false,
                    },
                )
            })
            .collect();
        choices.sort_by_key(|(_, choice)| choice.unavailable.is_some());
        let host = self.extensions.read(cx);
        for provider in &host.forge_providers() {
            let name = provider.title();
            choices.push((
                if host.forge_account_connected(provider.id()) {
                    format!("{name} account…")
                } else {
                    format!("Connect {name} account…")
                },
                CommandChoice {
                    target: CommandTarget::ConnectAccount(provider.id().to_owned()),
                    key: None,
                    unavailable: None,
                    current: false,
                },
            ));
        }
        for option in self.source_options(cx).unwrap_or_default() {
            if option.kind == SourceKind::Sample {
                continue;
            }
            choices.push((
                format!("Source: {}", option.label),
                CommandChoice {
                    target: CommandTarget::Source(option.kind),
                    key: None,
                    unavailable: None,
                    current: option.selected,
                },
            ));
        }
        // Last, so that they do not stand before the commands of the review.
        let pages = [(FILES, "", FILES_NAME)];
        for (id, _, name) in SETTINGS.into_iter().chain(pages) {
            choices.push((
                format!("Settings: {name}…"),
                CommandChoice {
                    target: CommandTarget::Setting(id),
                    key: None,
                    unavailable: None,
                    current: false,
                },
            ));
        }
        if let Some(name) = managed_page(self.preferences.read(cx).layers()) {
            choices.push((
                format!("Settings: {name}…"),
                CommandChoice {
                    target: CommandTarget::Setting(MANAGED),
                    key: None,
                    unavailable: None,
                    current: false,
                },
            ));
        }
        for entry in self.extensions.read(cx).entries() {
            choices.push((
                format!("Settings: {} plugin…", entry.name()),
                CommandChoice {
                    target: CommandTarget::Plugin(entry.id().to_owned()),
                    key: None,
                    unavailable: None,
                    current: false,
                },
            ));
            for setting in entry.settings().settings() {
                let key = setting.key().to_owned();
                choices.push((
                    format!("Settings: {}: {}…", entry.name(), setting.title()),
                    CommandChoice {
                        target: CommandTarget::PluginSetting(entry.id().to_owned(), key),
                        key: None,
                        unavailable: None,
                        current: false,
                    },
                ));
            }
        }
        choices.sort_by_key(|(_, choice)| choice.unavailable.is_some());
        choices
    }

    pub(super) fn run_command_choice(
        &mut self,
        target: CommandTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            CommandTarget::Registered(id) => self.run_command(id, window, cx),
            CommandTarget::Source(kind) => self.choose_source(kind, window, cx),
            CommandTarget::Setting(id) => self.open_settings(Some(id.into()), window, cx),
            CommandTarget::Plugin(id) => {
                self.open_settings(Some(plugin_setting(&id)), window, cx);
            }
            CommandTarget::PluginSetting(id, key) => {
                self.open_settings(Some(declared_setting(&id, &key)), window, cx);
            }
            CommandTarget::ConnectAccount(provider) => {
                self.open_account(&provider, None, window, cx)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    const NOT_COMMANDS: &[&str] = &[
        // Home and End inside the file list move its cursor like any list's;
        // "Next file" and "Previous file" are the commands.
        "proofread::ShowFirstFile",
        "proofread::ShowLastFile",
        // Enter in the file list and Esc in the diff move the keyboard between
        // the two panes; they run nothing.
        "proofread::FocusDiff",
        "proofread::FocusFileList",
    ];

    #[gpui_kit::test]
    fn every_action_bound_to_a_key_in_the_workspace_is_a_registered_command(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::init);
        let registered: Vec<&'static str> = COMMANDS
            .iter()
            .filter_map(|command| command.action)
            .map(|action| action().name())
            .collect();
        let missing: Vec<String> = cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap
                .bindings()
                .filter_map(|binding| {
                    let context = binding.predicate()?.to_string();
                    let in_scope = ["ProofreadWorkspace", "ProofreadDetail", "ProofreadFiles"]
                        .iter()
                        .any(|scope| context.contains(scope));
                    let name = binding.action().name();
                    (in_scope && !registered.contains(&name) && !NOT_COMMANDS.contains(&name))
                        .then(|| format!("{name} ({context})"))
                })
                .collect()
        });
        assert!(
            missing.is_empty(),
            "bound to a key but not in the command registry: {missing:#?}"
        );
    }

    #[test]
    fn what_the_palette_lists_first_in_a_review_is_registered() {
        for id in IN_A_REVIEW {
            assert!(COMMANDS.iter().any(|command| command.id == id), "{id}");
        }
    }

    #[gpui_kit::test]
    fn no_ctrl_alt_chord_is_bound_anywhere(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let chords: Vec<String> = cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap
                .bindings()
                // The Kit's text fields add a cursor with Ctrl+Alt+Up and Down on Windows.
                .filter(|binding| !binding.action().name().starts_with("input::"))
                .filter(|binding| {
                    binding
                        .keystrokes()
                        .iter()
                        .any(|keystroke| keystroke.modifiers().control && keystroke.modifiers().alt)
                })
                .map(|binding| {
                    format!(
                        "{} -> {}",
                        binding
                            .keystrokes()
                            .iter()
                            .map(|keystroke| keystroke.key().to_owned())
                            .collect::<Vec<_>>()
                            .join(" "),
                        binding.action().name()
                    )
                })
                .collect()
        });
        assert!(
            chords.is_empty(),
            "the single keys replaced the Ctrl+Alt chords: {chords:#?}"
        );
    }

    #[test]
    fn every_command_id_a_control_runs_is_registered() {
        let mut unknown = Vec::new();
        let mut checked = 0;
        for file in crate::ui_sources::files() {
            let text = std::fs::read_to_string(&file).expect("a readable source file");
            for opener in [".run_command(\"", "PickerChoice::Run(\""] {
                for part in text.split(opener).skip(1) {
                    let Some((id, _)) = part.split_once('"') else {
                        continue;
                    };
                    checked += 1;
                    if !COMMANDS.iter().any(|command| command.id == id) {
                        unknown.push(format!("{}: {id}", file.display()));
                    }
                }
            }
        }
        assert!(checked >= 8, "the scan found only {checked} literal ids");
        assert!(unknown.is_empty(), "{unknown:#?}");
    }

    #[gpui_kit::test]
    fn the_keys_of_the_table_are_bound_to_the_commands_that_show_them(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let table = [
            ("next-change", "N"),
            ("previous-change", "P"),
            ("next-file", "]"),
            ("previous-file", "["),
            ("select-previous-line", "Up"),
            ("select-next-line", "Down"),
            ("extend-selection-up", "Shift+Up"),
            ("extend-selection-down", "Shift+Down"),
            ("mark-reviewed", "R"),
            ("unreview", "U"),
            ("write-line-finding", "C"),
            ("write-file-finding", "Shift+C"),
            ("edit-finding", "E"),
            ("next-finding", "F"),
            ("next-thread", "T"),
            ("submit-review", "S"),
            ("switch-diff-layout", "V"),
            ("go-to-definition", "D"),
            ("show-uses", "Shift+D"),
            ("go-back", "Alt+Left"),
            ("go-forward", "Alt+Right"),
            ("switch-files-view", "O"),
            ("verdict-comment", "1"),
            ("verdict-approve", "2"),
            ("verdict-request-changes", "3"),
            ("go-to-file", "Ctrl+G"),
            ("toggle-sidebar", "Ctrl+B"),
            ("zoom-in", "Ctrl++"),
            ("zoom-out", "Ctrl+-"),
            ("reset-zoom", "Ctrl+0"),
            ("settings", "Ctrl+,"),
            (
                "keyboard-shortcuts",
                if cfg!(target_os = "macos") {
                    "Ctrl+?"
                } else {
                    "?"
                },
            ),
            ("send-review", "Ctrl+Shift+Enter"),
            ("open-in-editor", "Ctrl+Shift+E"),
            ("update-review", "Ctrl+Shift+U"),
            ("review-selected-commit", "Enter"),
        ];
        let wrong: Vec<String> = cx.update(|cx| {
            table
                .iter()
                .filter_map(|(id, key)| {
                    let command = COMMANDS.iter().find(|command| command.id == *id);
                    let shown = command
                        .and_then(|command| command.action)
                        .and_then(|action| bound_key(action().as_ref(), cx))
                        .map(|stroke| Kbd::format(&stroke));
                    let key = proofread_keys::written(key);
                    (shown.as_deref() != Some(key.as_str()))
                        .then(|| format!("{id}: wanted {key}, bound to {shown:?}"))
                })
                .collect()
        });
        assert!(wrong.is_empty(), "{wrong:#?}");
        let palette = cx.update(|cx| bound_key(&OpenCommandPalette, cx).map(|k| Kbd::format(&k)));
        assert_eq!(palette, Some(proofread_keys::written("Ctrl+K")));
    }
}
