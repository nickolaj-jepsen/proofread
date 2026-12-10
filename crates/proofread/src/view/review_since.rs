//! What a branch gained since the reviewer last reviewed it.
//!
//! The Review menu's *New since your last review* and, later, the sidebar's
//! quiet "3 new" are both this: the newest review record on the branch that
//! holds work, its head, and how that head compares with the branch's tip now.
//! The records are in memory; the comparison walks the commit graph, so it is
//! read on the background executor ([`Proofread::prepare_since`]) and answered
//! from the cache ([`Proofread::since_of`]).

use proofread_git::{NewSince, RefKind, RefTip};
use proofread_review_index::KnownReview;
use proofread_workspace_store::{SavedBranch, SavedSubject};

use super::*;

/// What a branch gained since the reviewer's last review of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Since {
    /// The full name of the branch.
    pub(super) branch: String,
    /// The full id of its tip when this was read.
    pub(super) tip: String,
    /// The full id of the head of the review it is counted from.
    pub(super) head: String,
    /// The day of that review as the reviewer reads it ("9 Dec").
    pub(super) reviewed_on: String,
    /// How many commits the tip has that the head does not.
    pub(super) count: usize,
    /// Whether the head is no longer part of the branch.
    pub(super) rewritten: bool,
}

/// How many branches' reads are kept.
const SINCE_KEPT: usize = 64;

/// The review the comparison starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LastReview {
    head: String,
    touched: i64,
}

/// What one read was made from: a different tip or head makes it stale.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SinceKey {
    path: std::path::PathBuf,
    branch: String,
    tip: String,
    last: LastReview,
}

/// The read of one branch against the head of its last review.
pub(super) struct SinceRead {
    key: SinceKey,
    result: Option<Result<NewSince, String>>,
    task: Option<Task<()>>,
}

/// Whether `saved` was a review of `branch` (its short name): a named-branch
/// review through its feature, any other through where it was chosen.
fn is_on(saved: &SavedBranch, branch: &str) -> bool {
    match &saved.shape {
        Some(shape) if shape.preset != proofread_comparison::ReviewPreset::Branch => {
            saved.on.as_deref() == Some(branch)
        }
        _ => saved.feature.name() == branch,
    }
}

/// The newest review of `branch` in `repository` that holds work: a finding
/// or a mark. A review that was only looked at is not one.
fn last_review(records: &[KnownReview], repository: &str, branch: &str) -> Option<LastReview> {
    records
        .iter()
        .filter(|known| known.work)
        .filter_map(|known| match known.review.subject() {
            SavedSubject::Branch(saved)
                if saved.repository == repository && is_on(saved, branch) =>
            {
                Some(LastReview {
                    head: saved.feature.id().to_owned(),
                    touched: known.touched,
                })
            }
            _ => None,
        })
        .max_by_key(|last| last.touched)
}

/// "9 Dec": the day without its year.
fn day(seconds: i64) -> String {
    let date = proofread_clock::describe_date(seconds.max(0) as u64);
    date.rsplit_once(' ')
        .map_or(date.clone(), |(day, _)| day.to_owned())
}

fn is_branch(tip: &RefTip) -> bool {
    matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking)
        && !tip.name().ends_with("/HEAD")
}

impl Proofread {
    /// Start reading, for every branch that has a review with work, how far it
    /// has moved since that review, unless that is known or under way. The
    /// graph is walked on the background executor.
    pub(super) fn prepare_since(&mut self, cx: &mut Context<Self>) {
        let local = self.local.read(cx);
        let (Some(summary), Some(catalog)) = (local.summary(), local.catalog()) else {
            return;
        };
        let repository = summary.id().as_str().to_owned();
        let path = summary.path().to_path_buf();
        let keys: Vec<SinceKey> = catalog
            .refs()
            .iter()
            .filter(|tip| is_branch(tip))
            .filter_map(|tip| {
                Some(SinceKey {
                    path: path.clone(),
                    branch: tip.name().to_owned(),
                    tip: tip.oid().to_owned(),
                    last: last_review(self.reviews.known(), &repository, &tip.display())?,
                })
            })
            .collect();
        for key in keys {
            if self.since.iter().any(|read| read.key == key) {
                continue;
            }
            self.since.retain(|read| read.key.branch != key.branch);
            while self.since.len() >= SINCE_KEPT {
                self.since.remove(0);
            }
            let (asked, answered) = (key.clone(), key.clone());
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        proofread_git::read_new_since(&asked.path, &asked.last.head, &asked.tip)
                            .map_err(|problem| problem.message().to_owned())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    if let Some(read) = this.since.iter_mut().find(|read| read.key == answered) {
                        read.result = Some(result);
                        read.task = None;
                        cx.notify();
                    }
                })
                .ok();
            });
            self.since.push(SinceRead {
                key,
                result: None,
                task: Some(task),
            });
        }
    }

    /// What `branch` (a full reference name) gained since the review of it
    /// that holds work, once [`Self::prepare_since`] has read it. `None` when
    /// it has no such review, or the read is not in yet or failed.
    ///
    /// The count is the one *New since your last review* shows, and the one a
    /// branch row shows as "3 new".
    pub(super) fn since_of(&self, branch: &str) -> Option<Since> {
        let read = self.since.iter().find(|read| read.key.branch == branch)?;
        let found = read.result.as_ref()?.as_ref().ok()?;
        Some(Since {
            branch: read.key.branch.clone(),
            tip: read.key.tip.clone(),
            head: read.key.last.head.clone(),
            reviewed_on: day(read.key.last.touched),
            count: found.count(),
            rewritten: found.rewritten(),
        })
    }

    /// Every branch's [`Since`] that is read.
    pub(super) fn all_since(&self) -> Vec<Since> {
        self.since
            .iter()
            .filter_map(|read| self.since_of(&read.key.branch))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_reads_without_its_year() {
        assert_eq!(day(1_765_324_800), "10 Dec");
    }
}
