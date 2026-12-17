use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use proofread_git::{
    UncommittedChanges, UncommittedReview, UncommittedSide, read_uncommitted,
    read_uncommitted_side, uncommitted_id,
};

use super::*;

/// How many times as long as a read of the counts took the next one waits.
const REST: u32 = 10;

#[derive(Clone)]
pub(crate) enum HistoryRow {
    Commit { index: usize, graph: GraphRow },
    Uncommitted { id: ComparisonId, graph: GraphRow },
}

impl HistoryRow {
    pub(crate) fn graph(&self) -> &GraphRow {
        match self {
            Self::Commit { graph, .. } | Self::Uncommitted { graph, .. } => graph,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CheckoutChanges {
    id: ComparisonId,
    path: PathBuf,
    name: String,
    current: bool,
    changes: Result<UncommittedChanges, String>,
}

impl CheckoutChanges {
    pub(crate) fn id(&self) -> &ComparisonId {
        &self.id
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn is_current(&self) -> bool {
        self.current
    }

    pub(crate) fn title(&self) -> String {
        if self.current {
            "Uncommitted changes".to_owned()
        } else {
            format!("Uncommitted changes in {}", self.name)
        }
    }

    pub(crate) fn changes(&self) -> Result<&UncommittedChanges, &str> {
        self.changes.as_ref().map_err(String::as_str)
    }

    pub(crate) fn dirty(&self) -> Option<&UncommittedChanges> {
        self.changes
            .as_ref()
            .ok()
            .filter(|changes| !changes.is_empty())
    }
}

pub(crate) fn counts(changes: &UncommittedChanges) -> String {
    [
        (changes.staged(), "staged"),
        (changes.unstaged(), "unstaged"),
        (changes.conflicted(), "in conflict"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} {what}"))
    .collect::<Vec<_>>()
    .join(" · ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UncommittedRequest {
    pub(crate) id: ComparisonId,
    pub(crate) path: PathBuf,
    pub(crate) side: UncommittedSide,
}

#[derive(Default)]
pub(super) struct Uncommitted {
    context: Option<String>,
    checkouts: Vec<CheckoutChanges>,
    counting: Option<Task<()>>,
    rested: Option<Instant>,
    preparing: Option<(ReadId, UncommittedRequest)>,
    task: Option<Task<()>>,
}

impl Uncommitted {
    pub(super) fn cancel(&mut self) {
        self.preparing = None;
        self.task = None;
    }
}

pub(super) type Standing = Vec<(ComparisonId, String)>;

pub(super) fn append(
    history: &mut Vec<HistoryEntry>,
    graph: &mut Vec<HistoryRow>,
    lanes: &mut GraphLanes,
    page: &[HistoryEntry],
    standing: &Standing,
) {
    for entry in page {
        lay(graph, lanes, history.len(), entry, standing);
        history.push(entry.clone());
    }
}

fn lay(
    graph: &mut Vec<HistoryRow>,
    lanes: &mut GraphLanes,
    index: usize,
    entry: &HistoryEntry,
    standing: &Standing,
) {
    for (id, on) in standing {
        if on == entry.oid() {
            graph.push(HistoryRow::Uncommitted {
                id: id.clone(),
                graph: lanes.push_standing(id.as_str(), on, &branches_of(entry)),
            });
        }
    }
    graph.push(HistoryRow::Commit {
        index,
        graph: push_entry(lanes, entry),
    });
}

impl LocalGit {
    pub(crate) fn checkouts(&self) -> &[CheckoutChanges] {
        if self.uncommitted.context.is_some() && self.uncommitted.context == self.catalog_key() {
            &self.uncommitted.checkouts
        } else {
            &[]
        }
    }

    pub(crate) fn dirty_checkout(&self, id: &ComparisonId) -> Option<&CheckoutChanges> {
        self.checkouts()
            .iter()
            .find(|checkout| checkout.id() == id && checkout.dirty().is_some())
    }

    /// The rows that stand in the graph. The graph shows the history as it was
    /// read, so this window's checkout stands where it stood then, even when
    /// its `HEAD` has moved since.
    pub(super) fn standing(&self) -> Standing {
        let open = self.summary().and_then(RepositorySummary::head_oid);
        self.checkouts()
            .iter()
            .filter_map(|checkout| {
                let changes = checkout.dirty()?;
                let on = open
                    .filter(|_| checkout.current)
                    .or_else(|| changes.head())?;
                Some((checkout.id.clone(), on.to_owned()))
            })
            .collect()
    }

    pub(crate) fn graph_rows(&self) -> &[HistoryRow] {
        match &self.state {
            LocalRepositoryState::Open { graph, .. } => graph,
            _ => &[],
        }
    }

    pub(crate) fn row_order(&self) -> Vec<ComparisonId> {
        let entries = self.history_entries();
        self.graph_rows()
            .iter()
            .filter_map(|row| match row {
                HistoryRow::Commit { index, .. } => {
                    entries.get(*index).map(HistoryEntry::comparison_id)
                }
                HistoryRow::Uncommitted { id, .. } => Some(id.clone()),
            })
            .collect()
    }

    fn lay_graph_again(&mut self) {
        let standing = self.standing();
        let LocalRepositoryState::Open {
            summary,
            history,
            graph,
            lanes,
            ref_tips,
            ..
        } = &mut self.state
        else {
            return;
        };
        let hidden = self.eyes.get(summary.id().as_str()).unwrap_or(&NONE_HIDDEN);
        *lanes = first_lanes(summary, ref_tips, self.target.as_deref(), hidden);
        graph.clear();
        for (index, entry) in history.iter().enumerate() {
            lay(graph, lanes, index, entry, &standing);
        }
    }

    pub(crate) fn tick_uncommitted(&mut self, cx: &mut Context<Self>) {
        if self
            .uncommitted
            .rested
            .is_none_or(|rested| Instant::now() >= rested)
        {
            self.count_uncommitted(cx);
        }
    }

    pub(crate) fn count_uncommitted(&mut self, cx: &mut Context<Self>) {
        if self.uncommitted.counting.is_some() || self.host.is_remote() {
            return;
        }
        let (Some(context), Some(catalog), Some(summary)) =
            (self.catalog_key(), self.catalog.as_ref(), self.summary())
        else {
            return;
        };
        let open = summary.path().to_path_buf();
        let mut found: Vec<(PathBuf, String)> = catalog
            .worktrees()
            .iter()
            .filter(|worktree| worktree.problem().is_none())
            .map(|worktree| (worktree.path().to_path_buf(), worktree.name().to_owned()))
            .collect();
        let open_name = summary.display_name();
        self.uncommitted.counting = Some(cx.spawn(async move |this, cx| {
            let (checkouts, took) = cx
                .background_spawn(async move {
                    let started = Instant::now();
                    let real =
                        |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
                    let open = real(&open);
                    // The main checkout cannot always be told from the Git
                    // directory, so the one that is open is counted regardless.
                    if !found.iter().any(|(path, _)| real(path) == open) {
                        found.insert(0, (open.clone(), open_name));
                    }
                    let checkouts: Vec<CheckoutChanges> = found
                        .into_iter()
                        .map(|(path, name)| CheckoutChanges {
                            id: uncommitted_id(&path),
                            current: real(&path) == open,
                            changes: read_uncommitted(&path)
                                .map_err(|problem| problem.message().to_owned()),
                            path,
                            name,
                        })
                        .collect();
                    (checkouts, started.elapsed())
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_count(context, checkouts, took, cx)
            })
            .ok();
        }));
    }

    fn finish_count(
        &mut self,
        context: String,
        checkouts: Vec<CheckoutChanges>,
        took: Duration,
        cx: &mut Context<Self>,
    ) {
        self.uncommitted.counting = None;
        self.uncommitted.rested = Some(Instant::now() + took * REST);
        if self.catalog_key().as_deref() != Some(context.as_str()) {
            self.count_uncommitted(cx);
            return;
        }
        self.keep_checkouts(context, checkouts, cx);
    }

    fn keep_checkouts(
        &mut self,
        context: String,
        checkouts: Vec<CheckoutChanges>,
        cx: &mut Context<Self>,
    ) {
        if self.uncommitted.context.as_ref() == Some(&context)
            && self.uncommitted.checkouts == checkouts
        {
            return;
        }
        let before = self.standing();
        self.uncommitted.context = Some(context);
        self.uncommitted.checkouts = checkouts;
        if self.standing() != before {
            self.lay_graph_again();
        }
        cx.emit(LocalGitEvent::UncommittedCounted);
        cx.notify();
    }

    pub(crate) fn request_uncommitted(
        &mut self,
        request: UncommittedRequest,
        visit: u64,
        cx: &mut Context<Self>,
    ) {
        self.cancel_commit();
        let generation = self.session.generation();
        let read = self.next_read(generation, visit);
        self.uncommitted.preparing = Some((read, request.clone()));
        let tools = Arc::clone(&self.tools);
        self.uncommitted.task = Some(cx.spawn(async move |this, cx| {
            let wanted = request.clone();
            let prepared = cx
                .background_spawn(async move {
                    let review = read_uncommitted_side(&wanted.path, wanted.side)
                        .map_err(|problem| problem.message().to_owned())?;
                    let presentation =
                        ComparisonPresentation::prepare(review.comparison(), &tools)?;
                    Ok::<_, String>((review, presentation))
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_uncommitted(read, request, prepared, cx)
            })
            .ok();
        }));
    }

    fn finish_uncommitted(
        &mut self,
        read: ReadId,
        request: UncommittedRequest,
        prepared: Result<(UncommittedReview, ComparisonPresentation), String>,
        cx: &mut Context<Self>,
    ) {
        if !self.session.is_current(read.0)
            || self.uncommitted.preparing.as_ref() != Some(&(read, request.clone()))
        {
            return;
        }
        self.uncommitted.preparing = None;
        if let Ok((review, _)) = &prepared {
            // These counts are the newest: a count that started before them
            // would say the comparison is behind, so it is started over.
            let recount = self.uncommitted.counting.take().is_some();
            if let Some(context) = self.uncommitted.context.clone() {
                let mut checkouts = self.uncommitted.checkouts.clone();
                if let Some(checkout) = checkouts.iter_mut().find(|held| held.id == request.id) {
                    checkout.changes = Ok(review.changes().clone());
                }
                self.keep_checkouts(context, checkouts, cx);
            }
            if recount {
                self.count_uncommitted(cx);
            }
        }
        cx.emit(LocalGitEvent::UncommittedPrepared {
            request,
            prepared: prepared
                .map(|(review, presentation)| (Box::new(review), Box::new(presentation))),
        });
        cx.notify();
    }
}
