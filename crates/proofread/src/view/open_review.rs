//! The state of the review on screen, apart from the repository's.
//!
//! The window shows one review at a time. Everything that belongs to it (its
//! private draft and editor, coverage, shared threads, the submission and
//! handoff, the analyzers and runs, the pinned revisions and a pending update,
//! and the review's outline) lives here, so the root view keeps only what
//! describes the repository and the window. The owner is created with the
//! window and reset or replaced as one value when the review changes.

use std::collections::BTreeSet;

use gpui_kit::*;
use proofread_review::{ComparisonId, GroupId};

use super::Proofread;
use super::analyzers::AnalyzerUi;
use super::column::ColumnState;
use super::composer::Composer;
use super::discussion::DiscussionState;
use super::finish::{SubmissionState, new_finish_panel};
use super::finish_handoff_window::HandoffUi;
use super::finish_panel::FinishPanel;
use super::runs::RunsUi;
use crate::actions::ActionUi;
use crate::branch::BranchReview;
use crate::coverage::Coverage;
use crate::filters::FilterUi;
use crate::findings::Findings;
use proofread_workspace_store::SavedReview;

pub(super) struct OpenReview {
    /// The reviewer's private draft of the review on screen, and what its last
    /// change said. It is local to this device and never sent.
    pub(super) findings: Findings,
    /// Whether the list column's views are open over the diff, in a window too
    /// narrow to keep the column beside it.
    pub(super) narrow_list: bool,
    /// The reviewer's private coverage marks of the review on screen and the
    /// coverage mode. Local to this device and never sent.
    pub(super) coverage: Coverage,
    /// The composer, while one is open.
    pub(super) composer: Option<Composer>,
    /// The pull request's threads, and the replies being written to
    /// it. Shared threads are kept apart from the private draft above.
    pub(super) discussion: DiscussionState,
    /// Keyboard ownership of the reply confirmation.
    pub(super) reply_focus: FocusHandle,
    /// What the window asked the host for in finishing the review, and where
    /// the reviewer went from the panel.
    pub(super) submission: SubmissionState,
    /// The Finish review panel: the verdict chosen, the summary, what GitHub
    /// last accepted, and the panel's keyboard focus.
    pub(super) finish: Entity<FinishPanel>,
    /// Draws the window again when the panel changes by itself.
    _finish_observer: Subscription,
    /// What the window asks of the draft and the host for the agent handoff,
    /// the second side of the Finish review panel.
    pub(super) handoff: HandoffUi,
    /// The list column: its open tab and what was typed in the name filter.
    pub(super) column: ColumnState,
    /// The plugin file filter on the changed-file list, and what was said of it.
    pub(super) file_filter: FilterUi,
    /// The plugin finding action being asked about, if one is.
    pub(super) action: ActionUi,
    /// The trusted analyzers running on the review, and what the last said.
    pub(super) analyzers: AnalyzerUi,
    /// What the Plugin runs view shows of a run: the list, one run inspected, or its undo.
    pub(super) runs: RunsUi,
    /// Whether the description is shown under the band of a pull request in a
    /// source that lists several reviews, which has no list column to hold it.
    pub(super) description_open: bool,
    /// The commits of the pull request whose details are open.
    pub(super) commits_expanded: std::collections::BTreeSet<String>,
    /// The review a previous run was reading, while it is being brought back or
    /// cannot be: its notice, retry and draft live here until the review is on
    /// screen again or the reviewer leaves it.
    pub(super) resume: Option<super::resume::Resume>,
    /// The review the state file says is open, so a write is made only when the
    /// review, its mode, its file or its change really moved.
    pub(super) committed_review: Option<SavedReview>,
    /// What the workspace knows about the review being behind its source.
    pub(super) revisions: crate::revisions::Revisions,
    /// The update that was asked for and has not been applied yet.
    pub(super) pending_update: Option<super::revisions::PendingUpdate>,
    /// *New since your last review* was chosen: once the review is read, it
    /// is updated to the branch's tip and the scope is turned on.
    pub(super) new_since: bool,
    /// The review was opened to read what it is of now: once it is read, it is
    /// updated.
    pub(super) catch_up: bool,
    /// A finding chosen outside the scope, revealed once all changes are read.
    pub(super) reveal_after_read: Option<proofread_review::FindingId>,
    /// The branch comparison on screen, when the reviewer is reading a branch
    /// rather than a commit. Its pinned revisions, not any branch name, say
    /// what is shown.
    pub(super) branch: Option<BranchReview>,
    /// The target the reviewer chose while the feature is still to be chosen.
    pub(super) branch_target: Option<proofread_git::RefTip>,
    /// The commit that was selected when the branch review began, so closing
    /// the review returns to it.
    pub(super) before_branch: Option<ComparisonId>,
    /// The review group the user selected, by its stable identity.
    pub(super) selected_group: Option<GroupId>,
    /// Which of that group's ordered destinations is shown. Only navigation
    /// uses this position; the destination itself is always resolved by
    /// comparison, snapshot, and file identity.
    pub(super) group_member: usize,
    /// A group whose reference no longer resolves, with the outcome.
    pub(super) group_problem: Option<String>,
    /// The review the grouping provider was last asked about, so a host
    /// notification that changed nothing about the review does not re-request
    /// groups.
    pub(super) observed_groups_for: Option<String>,
}

impl OpenReview {
    pub(super) fn new(findings: Findings, cx: &mut Context<Proofread>) -> Self {
        let (finish, finish_observer) = new_finish_panel(cx);
        Self {
            findings,
            narrow_list: false,
            coverage: Coverage::default(),
            composer: None,
            discussion: DiscussionState::default(),
            reply_focus: cx.focus_handle().tab_stop(true),
            submission: SubmissionState::default(),
            finish,
            _finish_observer: finish_observer,
            handoff: HandoffUi::default(),
            column: ColumnState::default(),
            file_filter: FilterUi::default(),
            action: ActionUi::default(),
            analyzers: AnalyzerUi::new(),
            runs: RunsUi::new(),
            description_open: false,
            commits_expanded: BTreeSet::new(),
            resume: None,
            committed_review: None,
            revisions: crate::revisions::Revisions::default(),
            pending_update: None,
            new_since: false,
            catch_up: false,
            reveal_after_read: None,
            branch: None,
            branch_target: None,
            before_branch: None,
            selected_group: None,
            group_member: 0,
            group_problem: None,
            observed_groups_for: None,
        }
    }

    /// Put a review that has nothing of the previous one in its place.
    ///
    /// Every way of switching the window to another review goes through here,
    /// so a field added to [`OpenReview`] is reset by construction and nothing
    /// (the selection, the editor, a dialog's state, a notice, a pending update,
    /// the outline) can be left over. Only what belongs to the device or the
    /// window, not to a review, is carried across: where this device keeps
    /// drafts, replies, marks and the history of what was sent, the reviewer's
    /// coverage mode, and what the workspace file already records as the open
    /// review. That last one is the file's state, not this review's: resetting
    /// it would make the next `note_review` compare nothing with nothing and
    /// skip the write that records the review being left.
    pub(super) fn replace(&mut self, cx: &mut Context<Proofread>) {
        let journal = self.findings.ledger().journal().clone();
        let mut next = Self::new(Findings::with_store(self.findings.store(), journal), cx);
        next.discussion = DiscussionState::with_store(self.discussion.store());
        next.coverage = Coverage::with_store(self.coverage.store());
        next.committed_review = self.committed_review.clone();
        // A run under way outlives the review it was started for: leaving that
        // review does not cancel it, and its result is recorded there and said
        // where the reviewer is, as discarded.
        next.analyzers.carry_runs_from(&mut self.analyzers);
        *self = next;
    }

    /// Forget what the source being left showed: the description, the branch
    /// comparison with its pinned revisions and update, and the outline's
    /// selection. The private draft, coverage and threads are kept by review
    /// on disk and are not touched.
    pub(super) fn leave_source(&mut self) {
        self.description_open = false;
        self.commits_expanded.clear();
        self.branch = None;
        self.pending_update = None;
        self.revisions.clear();
        self.branch_target = None;
        self.before_branch = None;
        self.selected_group = None;
        self.group_problem = None;
    }

    /// Stop pointing at an outline group.
    pub(super) fn leave_group(&mut self) {
        self.selected_group = None;
        self.group_member = 0;
    }
}
