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
use super::discussion::DiscussionState;
use super::findings::FindingEditor;
use super::handoff::HandoffUi;
use super::runs::RunsUi;
use super::submission::SubmissionState;
use crate::actions::ActionUi;
use crate::branch::BranchReview;
use crate::coverage::Coverage;
use crate::filters::FilterUi;
use crate::findings::Findings;
use crate::state::SavedReview;

pub(super) struct OpenReview {
    /// The reviewer's private draft of the review on screen, and what its last
    /// change said. It is local to this device and never sent.
    pub(super) findings: Findings,
    /// The reviewer's private coverage marks of the review on screen and the
    /// coverage mode. Local to this device and never sent.
    pub(super) coverage: Coverage,
    /// The finding editor, while one is open.
    pub(super) finding_editor: Option<FindingEditor>,
    /// Keyboard ownership of the private draft panel.
    pub(super) draft_focus: FocusHandle,
    /// The pull request's GitHub discussion, and the replies being written to
    /// it. Shared threads are kept apart from the private draft above.
    pub(super) discussion: DiscussionState,
    /// Keyboard ownership of the reply confirmation.
    pub(super) reply_focus: FocusHandle,
    /// The review being submitted to GitHub: the verdict chosen, the dialog,
    /// and what GitHub last accepted.
    pub(super) submission: SubmissionState,
    /// Keyboard ownership of the preview that precedes a submission.
    pub(super) submit_focus: FocusHandle,
    /// The agent handoff: its dialog and what the last copy or save said.
    pub(super) handoff: HandoffUi,
    /// The list column: its open tab and what was typed in the name filter.
    pub(super) column: ColumnState,
    /// The plugin file filter on the changed-file list, and what was said of it.
    pub(super) file_filter: FilterUi,
    /// The plugin finding action being asked about, if one is.
    pub(super) action: ActionUi,
    /// The trusted analyzers running on the review, and what the last said.
    pub(super) analyzers: AnalyzerUi,
    /// The dialog that inspects and undoes plugin runs.
    pub(super) runs: RunsUi,
    /// The words last said about the lines selected for a finding, so a later
    /// change of the selection can restate exactly those words and no other
    /// notice.
    pub(super) selection_hint: Option<String>,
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
        Self {
            findings,
            coverage: Coverage::default(),
            finding_editor: None,
            draft_focus: cx.focus_handle().tab_stop(true),
            discussion: DiscussionState::default(),
            reply_focus: cx.focus_handle().tab_stop(true),
            submission: SubmissionState::default(),
            submit_focus: cx.focus_handle().tab_stop(true),
            handoff: HandoffUi::default(),
            column: ColumnState::default(),
            file_filter: FilterUi::default(),
            action: ActionUi::default(),
            analyzers: AnalyzerUi::new(),
            runs: RunsUi::new(),
            selection_hint: None,
            description_open: false,
            commits_expanded: BTreeSet::new(),
            resume: None,
            committed_review: None,
            revisions: crate::revisions::Revisions::default(),
            pending_update: None,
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
    /// the outline) can be left over. Only what belongs to the window, not to a
    /// review, is carried across: where this device keeps drafts, replies,
    /// marks and the history of what was sent, and the reviewer's coverage mode.
    pub(super) fn replace(&mut self, cx: &mut Context<Proofread>) {
        let journal = self.findings.ledger().journal().clone();
        let mut next = Self::new(Findings::with_store(self.findings.store(), journal), cx);
        next.discussion = DiscussionState::with_store(self.discussion.store());
        next.coverage = Coverage::with_store(self.coverage.store());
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
