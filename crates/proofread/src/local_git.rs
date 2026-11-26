//! The local-repository capability: what is open, what its history is, and the
//! one commit comparison being prepared for it.
//!
//! This owner is deliberately narrow. It holds the repository the user opened,
//! the bounded history pages read so far, and at most one in-flight commit
//! preparation with the generation it belongs to. The window composes this
//! entity; it does not keep repository state itself, and no Git handle or
//! libgit2 type is stored here — every read opens and drops its own repository
//! on the background executor and returns owned review data.
//!
//! Results are applied only when the request that produced them is still
//! current: opening another repository increments the generation and cancels the
//! previous open, history, and commit work, so a late answer for a repository or
//! commit the workspace no longer shows is dropped instead of displayed.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, EventEmitter, Task};
use proofread_git::{
    CommitReview, HISTORY_PAGE_SIZE, HeadState, HistoryEntry, RefTip, RepositoryOpen,
    RepositorySummary,
};
use proofread_review::{ComparisonId, ComparisonTools};

use crate::graph::{GraphLanes, GraphRow};
use crate::presentation::ComparisonPresentation;

/// What the workspace knows about the repository it is showing.
pub(crate) enum LocalRepositoryState {
    /// No repository has been opened in this session.
    Closed,
    /// A path is being opened on the background executor.
    Opening {
        /// The path the user asked to open.
        path: PathBuf,
    },
    /// A repository with commits is open, with the pages read so far.
    Open {
        /// The opened repository and the checkout it came from.
        summary: RepositorySummary,
        /// The bounded history read so far, newest first.
        history: Vec<HistoryEntry>,
        /// The graph rows read so far, one per history entry, in the same order.
        graph: Vec<GraphRow>,
        /// The lanes the graph is currently drawing, carried to the next page
        /// so a page boundary is invisible in the topology.
        lanes: GraphLanes,
        /// Every reference the repository holds and the commit it names.
        ref_tips: Vec<RefTip>,
        /// Whether more commits remain on disk.
        has_more: bool,
        /// Why the next page could not be read, when it could not.
        problem: Option<String>,
    },
    /// The chosen path is not a repository Proofread can read.
    Failed {
        /// The path the user asked to open.
        path: PathBuf,
        /// Why it could not be opened.
        problem: String,
    },
}

/// What changed in the local-repository capability.
#[derive(Clone)]
pub(crate) enum LocalGitEvent {
    /// The repository, its history, or its loading state changed.
    RepositoryChanged,
    /// A commit's comparison is prepared and ready to display.
    Prepared {
        /// The comparison this result belongs to.
        comparison: ComparisonId,
        /// The commit's metadata and explicit comparison.
        review: Box<CommitReview>,
        /// The presentation computed off the UI thread.
        presentation: Box<ComparisonPresentation>,
    },
    /// A commit's comparison could not be prepared.
    PreparationFailed {
        /// The comparison this failure belongs to.
        comparison: ComparisonId,
        /// Why it could not be prepared.
        message: String,
    },
}

/// The local-repository capability owner.
pub(crate) struct LocalGit {
    state: LocalRepositoryState,
    /// Incremented whenever the repository context is replaced; results from an
    /// older generation are dropped.
    generation: u64,
    /// The comparison currently being prepared, if any.
    preparing: Option<ComparisonId>,
    /// The tools every comparison is prepared through, shared with the
    /// background executor.
    tools: Arc<ComparisonTools>,
    open_task: Option<Task<()>>,
    /// Whether a history page is already being read.
    ///
    /// Two reads started from the same cursor would append the same rows twice,
    /// so a request that arrives while one is in flight is dropped instead: the
    /// page it would have read is the page already on its way.
    page_in_flight: bool,
    history_task: Option<Task<()>>,
    commit_task: Option<Task<()>>,
}

impl LocalGit {
    /// Create the capability in its closed state.
    pub(crate) fn new(tools: Arc<ComparisonTools>, _cx: &mut Context<Self>) -> Self {
        Self {
            state: LocalRepositoryState::Closed,
            generation: 0,
            preparing: None,
            tools,
            open_task: None,
            page_in_flight: false,
            history_task: None,
            commit_task: None,
        }
    }

    /// The current state.
    pub(crate) fn state(&self) -> &LocalRepositoryState {
        &self.state
    }

    /// The opened repository, when one is open either way.
    pub(crate) fn summary(&self) -> Option<&RepositorySummary> {
        match &self.state {
            LocalRepositoryState::Open { summary, .. } => Some(summary),
            _ => None,
        }
    }

    /// Whether the checkout's `HEAD` names no commit yet.
    ///
    /// The checkout can be unborn while the repository still holds history: an
    /// orphaned `HEAD` names a branch that does not exist, and the local
    /// branches and cached remote-tracking refs remain readable. The history
    /// region says "no commits yet" only when there is none to show.
    pub(crate) fn is_unborn(&self) -> bool {
        matches!(
            self.summary().map(RepositorySummary::head),
            Some(HeadState::Unborn { .. })
        )
    }

    /// Open `path` as a local repository on the background executor.
    ///
    /// Any previous repository, its history, and its prepared comparison are
    /// replaced: an answer about another repository may not stay live.
    pub(crate) fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = LocalRepositoryState::Opening { path: path.clone() };
        self.preparing = None;
        self.commit_task = None;
        self.history_task = None;
        self.page_in_flight = false;
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        self.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { proofread_git::open(&path) })
                .await;
            this.update(cx, |this, cx| this.finish_open(generation, opened, cx))
                .ok();
        }));
    }

    /// Retain the opened repository state while another source is shown.
    ///
    /// Closing the workspace's view of a repository cancels its preparation, so
    /// no comparison may arrive after the workspace stopped showing it.
    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        self.preparing = None;
        self.commit_task = None;
        cx.notify();
    }

    fn finish_open(&mut self, generation: u64, opened: RepositoryOpen, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.state = match opened {
            RepositoryOpen::Ready(summary) => LocalRepositoryState::Open {
                summary,
                history: Vec::new(),
                graph: Vec::new(),
                lanes: GraphLanes::new(),
                ref_tips: Vec::new(),
                has_more: true,
                problem: None,
            },
            // A checkout whose `HEAD` is unborn is still opened: its other refs
            // may hold history that the workspace can show.
            RepositoryOpen::Unborn(summary) => LocalRepositoryState::Open {
                summary,
                history: Vec::new(),
                graph: Vec::new(),
                lanes: GraphLanes::new(),
                ref_tips: Vec::new(),
                has_more: true,
                problem: None,
            },
            RepositoryOpen::Unusable { path, problem } => {
                LocalRepositoryState::Failed { path, problem }
            }
            _ => return,
        };
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        if matches!(self.state, LocalRepositoryState::Open { .. }) {
            self.load_more(cx);
        }
    }

    /// Read the next bounded page of history.
    pub(crate) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.page_in_flight {
            return;
        }
        let (path, after) = match &self.state {
            LocalRepositoryState::Open {
                summary,
                history,
                has_more,
                ..
            } => {
                if !*has_more {
                    return;
                }
                (
                    summary.path().to_path_buf(),
                    history.last().map(|entry| entry.oid().to_owned()),
                )
            }
            _ => return,
        };
        let generation = self.generation;
        self.page_in_flight = true;
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    proofread_git::read_history(&path, after.as_deref(), HISTORY_PAGE_SIZE)
                })
                .await;
            this.update(cx, |this, cx| this.finish_history(generation, page, cx))
                .ok();
        }));
    }

    fn finish_history(
        &mut self,
        generation: u64,
        page: Result<proofread_git::HistoryPage, proofread_git::Problem>,
        cx: &mut Context<Self>,
    ) {
        // Whatever the outcome, no page is in flight any more: a later request
        // may read the next one.
        self.page_in_flight = false;
        if generation != self.generation {
            return;
        }
        let LocalRepositoryState::Open {
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            problem,
            ..
        } = &mut self.state
        else {
            return;
        };
        match page {
            Ok(page) => {
                // The lane model is carried across pages: each commit's row is
                // decided by the rows above it, so the edge that enters this
                // page was already decided when the previous page was read.
                for entry in page.entries() {
                    graph.push(lanes.push(entry.oid(), entry.parents()));
                    history.push(entry.clone());
                }
                *ref_tips = page.ref_tips().to_vec();
                *has_more = page.has_more();
                *problem = None;
            }
            Err(failure) => {
                *has_more = false;
                *problem = Some(failure.message().to_owned());
            }
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    /// Prepare one commit's comparison if it is part of the read history.
    ///
    /// The request carries the current generation; a result for another
    /// repository or an abandoned request is refused when it arrives.
    ///
    /// Returns why the request could not be started: no repository is open, or
    /// the comparison is not a commit of the history read so far. The caller
    /// reports that reason instead of leaving the detail region waiting for a
    /// result no request will ever produce.
    pub(crate) fn request_commit(
        &mut self,
        comparison: &ComparisonId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            self.preparing = None;
            return Err("No repository is open, so the commit cannot be read.".to_owned());
        };
        let Some(oid) = self
            .history_entries()
            .iter()
            .find(|entry| &entry.comparison_id() == comparison)
            .map(|entry| entry.oid().to_owned())
        else {
            self.preparing = None;
            return Err(
                "That commit is not part of the history read from this repository.".to_owned(),
            );
        };
        let generation = self.generation;
        let requested = comparison.clone();
        let tools = Arc::clone(&self.tools);
        self.preparing = Some(requested.clone());
        self.commit_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    let review = proofread_git::read_commit(&path, &oid)
                        .map_err(|problem| problem.message().to_owned())?;
                    let presentation =
                        ComparisonPresentation::prepare(review.comparison(), &tools)?;
                    Ok::<_, String>((review, presentation))
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_commit(generation, requested, prepared, cx)
            })
            .ok();
        }));
        Ok(())
    }

    fn finish_commit(
        &mut self,
        generation: u64,
        comparison: ComparisonId,
        prepared: Result<(CommitReview, ComparisonPresentation), String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation || self.preparing.as_ref() != Some(&comparison) {
            return;
        }
        self.preparing = None;
        match prepared {
            Ok((review, presentation)) => {
                cx.emit(LocalGitEvent::Prepared {
                    comparison,
                    review: Box::new(review),
                    presentation: Box::new(presentation),
                });
            }
            Err(message) => cx.emit(LocalGitEvent::PreparationFailed {
                comparison,
                message,
            }),
        }
        cx.notify();
    }

    /// The history rows read so far, newest first.
    pub(crate) fn history_entries(&self) -> &[HistoryEntry] {
        match &self.state {
            LocalRepositoryState::Open { history, .. } => history,
            _ => &[],
        }
    }

    /// The graph rows read so far, one per history entry, in the same order.
    pub(crate) fn graph_rows(&self) -> &[GraphRow] {
        match &self.state {
            LocalRepositoryState::Open { graph, .. } => graph,
            _ => &[],
        }
    }

    /// Every reference the repository holds, as of the last page read.
    ///
    /// The full name is the reference's identity; the short name is what a row
    /// or the chrome band shows.
    pub(crate) fn ref_tips(&self) -> &[RefTip] {
        match &self.state {
            LocalRepositoryState::Open { ref_tips, .. } => ref_tips,
            _ => &[],
        }
    }

    /// Whether commits remain on disk after the pages read so far.
    pub(crate) fn has_more(&self) -> bool {
        match &self.state {
            LocalRepositoryState::Open { has_more, .. } => *has_more,
            _ => false,
        }
    }
}

impl EventEmitter<LocalGitEvent> for LocalGit {}

/// A short statement of what `HEAD` names, for the chrome band.
///
/// The checkout's branch is shown beside — never instead of — the repository's
/// own identity: inspecting a repository is not the same question as which
/// branch is checked out. Worktree and ref pickers arrive with ticket 11.
pub(crate) fn head_label(head: &HeadState) -> String {
    match head {
        HeadState::Branch { name } => format!("branch {name}"),
        HeadState::Detached { short_oid } => format!("detached at {short_oid}"),
        HeadState::Unborn { branch: Some(name) } => format!("unborn {name}"),
        HeadState::Unborn { branch: None } => "unborn".to_owned(),
        _ => "head unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::ComparisonTools;

    /// A GPUI context test, not a UI interaction: it exercises the capability
    /// owner's own boundary, which no user surface can reach directly because
    /// the workspace only asks for commits it just listed.
    #[gpui_kit::test]
    fn a_commit_that_cannot_be_requested_says_why_instead_of_waiting(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| {
            let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
            let unknown = ComparisonId::new("git/0000000000000000000000000000000000000000");
            let outcome = local.update(cx, |local, cx| local.request_commit(&unknown, cx));
            let problem = outcome.expect_err("no repository is open, so nothing can be read");
            assert!(
                problem.contains("No repository is open"),
                "the reason names the missing repository: {problem}"
            );
            assert!(
                matches!(local.read(cx).state(), LocalRepositoryState::Closed),
                "a request that cannot start leaves no pending state"
            );
        });
    }
}
