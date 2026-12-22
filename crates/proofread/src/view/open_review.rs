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
    pub(super) findings: Findings,
    pub(super) narrow_list: bool,
    pub(super) coverage: Coverage,
    /// Whose marks the commits had that the review was last narrowed to.
    pub(super) part_key: Option<proofread_review::ReviewKey>,
    pub(super) composer: Option<Composer>,
    pub(super) discussion: DiscussionState,
    pub(super) reply_focus: FocusHandle,
    pub(super) submission: SubmissionState,
    pub(super) finish: Entity<FinishPanel>,
    _finish_observer: Subscription,
    pub(super) handoff: HandoffUi,
    pub(super) column: ColumnState,
    pub(super) file_filter: FilterUi,
    pub(super) action: ActionUi,
    pub(super) analyzers: AnalyzerUi,
    pub(super) runs: RunsUi,
    pub(super) description_open: bool,
    pub(super) commits_expanded: std::collections::BTreeSet<String>,
    pub(super) resume: Option<super::resume::Resume>,
    pub(super) committed_review: Option<SavedReview>,
    pub(super) revisions: crate::revisions::Revisions,
    pub(super) pending_update: Option<super::revisions::PendingUpdate>,
    pub(super) new_since: bool,
    pub(super) catch_up: bool,
    pub(super) reveal_after_read: Option<proofread_review::FindingId>,
    pub(super) branch: Option<BranchReview>,
    pub(super) branch_target: Option<proofread_git::RefTip>,
    pub(super) before_branch: Option<ComparisonId>,
    pub(super) selected_group: Option<GroupId>,
    pub(super) group_member: usize,
    pub(super) group_problem: Option<String>,
    pub(super) observed_groups_for: Option<String>,
}

impl OpenReview {
    pub(super) fn new(findings: Findings, cx: &mut Context<Proofread>) -> Self {
        let (finish, finish_observer) = new_finish_panel(cx);
        Self {
            findings,
            narrow_list: false,
            coverage: Coverage::default(),
            part_key: None,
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

    /// What the workspace file already records as the open review is carried
    /// across. It is the file's state, not this review's: resetting
    /// it would make the next `note_review` compare nothing with nothing and
    /// skip the write that records the review being left.
    pub(super) fn replace(&mut self, cx: &mut Context<Proofread>) {
        let journal = self.findings.ledger().journal().clone();
        let mut next = Self::new(Findings::with_store(self.findings.store(), journal), cx);
        next.discussion = DiscussionState::with_store(self.discussion.store());
        next.coverage = Coverage::with_store(self.coverage.store(), self.coverage.mode());
        next.committed_review = self.committed_review.clone();
        next.analyzers.carry_runs_from(&mut self.analyzers);
        *self = next;
    }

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

    pub(super) fn leave_group(&mut self) {
        self.selected_group = None;
        self.group_member = 0;
    }
}
