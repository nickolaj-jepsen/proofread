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

use crate::host::RepositoryHost;

use super::*;

/// Which review *New since your last review* updates.
enum Found {
    /// The branch's review on screen.
    Open,
    /// Its newest saved review.
    Saved(Box<KnownReview>),
    /// None: a new review, into the default branch.
    New(BranchRequest),
}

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
    /// When that review was last touched, to tell the newest from the rest.
    pub(super) touched: i64,
}

/// The review the comparison starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LastReview {
    head: String,
    touched: i64,
}

/// What one read was made from: a different tip or head makes it stale.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SinceKey {
    /// The repository the branch is in. The same path on another host is
    /// another repository, and its branches' counts are its own: a count read
    /// on one host is never shown for the other.
    repository: String,
    path: std::path::PathBuf,
    branch: String,
    tip: String,
    last: LastReview,
}

impl SinceKey {
    /// Whether `other` is about the same branch of the same repository.
    fn same_branch(&self, other: &SinceKey) -> bool {
        self.repository == other.repository && self.branch == other.branch
    }
}

/// What the keys were last worked out from: while none of it changes, the
/// keys are the same and are not worked out again.
#[derive(Debug, PartialEq, Eq)]
struct SinceInputs {
    path: std::path::PathBuf,
    repository: String,
    refs: Vec<RefTip>,
    reviews: u64,
}

/// The reads of every branch, of the open repository, that has a review with
/// work: one per branch, and none for a branch that has no such review.
#[derive(Default)]
pub(super) struct SinceReads {
    inputs: Option<SinceInputs>,
    reads: Vec<SinceRead>,
}

/// The read of one branch against the head of its last review.
struct SinceRead {
    /// What is asked now.
    key: SinceKey,
    task: Option<Task<()>>,
    /// The last read that landed, and what it was read for: it stays shown
    /// while a newer one is under way, so a count does not blink off.
    landed: Option<(SinceKey, Result<NewSince, String>)>,
}

impl SinceRead {
    fn since(&self) -> Option<Since> {
        let (key, result) = self.landed.as_ref()?;
        let found = result.as_ref().ok()?;
        Some(Since {
            branch: key.branch.clone(),
            tip: key.tip.clone(),
            head: key.last.head.clone(),
            reviewed_on: day(key.last.touched),
            count: found.count(),
            rewritten: found.rewritten(),
            touched: key.last.touched,
        })
    }

    /// Whether what landed is what is asked now.
    fn current(&self) -> bool {
        self.landed
            .as_ref()
            .is_some_and(|(key, _)| *key == self.key)
    }
}

/// The name a saved review counts as on: a named-branch review its feature,
/// any other where it was chosen.
fn on_name(saved: &SavedBranch) -> Option<&str> {
    match &saved.shape {
        Some(shape) if shape.preset != proofread_comparison::ReviewPreset::Branch => {
            saved.on.as_deref()
        }
        _ => Some(saved.feature.name()),
    }
}

/// The newest review of each branch (by short name) in `repository` that
/// holds work: a finding or a mark. A review that was only looked at is not
/// one.
fn last_reviews<'a>(
    records: &'a [KnownReview],
    repository: &str,
) -> std::collections::BTreeMap<&'a str, LastReview> {
    let mut last = std::collections::BTreeMap::<&str, LastReview>::new();
    for known in records.iter().filter(|known| known.work) {
        let SavedSubject::Branch(saved) = known.review.subject() else {
            continue;
        };
        if saved.repository != repository {
            continue;
        }
        let Some(name) = on_name(saved) else {
            continue;
        };
        if last
            .get(name)
            .is_none_or(|kept| kept.touched < known.touched)
        {
            last.insert(
                name,
                LastReview {
                    head: saved.feature.id().to_owned(),
                    touched: known.touched,
                },
            );
        }
    }
    last
}

/// "9 Dec": the day without its year, where the reviewer is.
fn day(seconds: i64) -> String {
    let date = proofread_clock::describe_local_date(seconds);
    date.rsplit_once(' ')
        .map_or(date.clone(), |(day, _)| day.to_owned())
}

fn is_branch(tip: &RefTip) -> bool {
    matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking)
        && !tip.name().ends_with("/HEAD")
}

/// Read, on the background executor, how far `key`'s tip is past its head.
/// `host` is where the repository lives, chosen once for this read: the same
/// call reads this machine or asks another host.
fn read_since(key: SinceKey, host: RepositoryHost, cx: &mut Context<Proofread>) -> Task<()> {
    let answered = key.clone();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                host.read_new_since(&key.path, &key.last.head, &key.tip)
                    .map_err(|problem| problem.message().to_owned())
            })
            .await;
        this.update(cx, |this, cx| {
            if let Some(read) = this
                .since
                .reads
                .iter_mut()
                .find(|read| read.key == answered)
            {
                read.landed = Some((answered, result));
                read.task = None;
                cx.notify();
            }
        })
        .ok();
    })
}

impl Proofread {
    /// Start reading, for every branch that has a review with work, how far it
    /// has moved since that review, unless that is known or under way. The
    /// graph is walked on the background executor. Nothing is worked out
    /// again while the branches, the review records and the repository stay
    /// as they were.
    pub(super) fn prepare_since(&mut self, cx: &mut Context<Self>) {
        let local = self.local.read(cx);
        let (Some(summary), Some(catalog)) = (local.summary(), local.catalog()) else {
            return;
        };
        let repository = summary.id().as_str().to_owned();
        let path = summary.path().to_path_buf();
        let host = local.host().clone();
        let unchanged = self.since.inputs.as_ref().is_some_and(|inputs| {
            inputs.path == path
                && inputs.repository == repository
                && inputs.reviews == self.reviews.generation()
                && inputs.refs.as_slice() == catalog.refs()
        });
        if unchanged {
            return;
        }
        let last = last_reviews(self.reviews.known(), &repository);
        let keys: Vec<SinceKey> = catalog
            .refs()
            .iter()
            .filter(|tip| is_branch(tip))
            .filter_map(|tip| {
                Some(SinceKey {
                    repository: repository.clone(),
                    path: path.clone(),
                    branch: tip.name().to_owned(),
                    tip: tip.oid().to_owned(),
                    last: last.get(tip.display().as_str())?.clone(),
                })
            })
            .collect();
        self.since.inputs = Some(SinceInputs {
            path,
            repository,
            refs: catalog.refs().to_vec(),
            reviews: self.reviews.generation(),
        });
        // A branch of another repository, or one whose review lost its work,
        // has nothing to say any more.
        self.since
            .reads
            .retain(|read| keys.iter().any(|key| key.same_branch(&read.key)));
        for key in keys {
            match self
                .since
                .reads
                .iter()
                .position(|read| read.key.same_branch(&key))
            {
                Some(at) if self.since.reads[at].key == key => {}
                Some(at) => {
                    self.since.reads[at].key = key.clone();
                    self.since.reads[at].task = Some(read_since(key, host.clone(), cx));
                }
                None => {
                    let task = read_since(key.clone(), host.clone(), cx);
                    self.since.reads.push(SinceRead {
                        key,
                        task: Some(task),
                        landed: None,
                    });
                }
            }
        }
    }

    /// *New since your last review*: Update review on the branch's own review
    /// (`branch` is a full name), then the scope on. The review on screen, or
    /// else the newest saved one of the branch, is that review, with its own
    /// target and mode; it is opened first when it is not on screen. Only a
    /// branch with no review of its own gets a new one, into the default
    /// branch at both tips. No separate review is made.
    pub(super) fn review_new_since(
        &mut self,
        branch: &str,
        since: proofread_workspace_store::SavedSince,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = {
            let local = self.local.read(cx);
            let (Some(summary), Some(catalog)) = (local.summary(), local.catalog()) else {
                return;
            };
            let find = |name: &str| catalog.refs().iter().find(|tip| tip.name() == name);
            let Some(feature) = find(branch) else {
                return;
            };
            let display = feature.display();
            let pin = |tip: &RefTip| PinnedRevision::new(tip.display(), tip.oid());
            let own = |request: &BranchRequest| {
                request.head().name() == display
                    && request.shape().is_none_or(|shape| {
                        shape.preset != proofread_comparison::ReviewPreset::Since
                    })
            };
            if self
                .review
                .branch
                .as_ref()
                .is_some_and(|open| own(open.request()))
            {
                Found::Open
            } else if let Some(known) = self.newest_review_of(summary.id().as_str(), &display) {
                Found::Saved(Box::new(known))
            } else if let Some(target) = catalog.default_branch().and_then(find) {
                Found::New(BranchRequest::new(
                    pin(target),
                    pin(feature),
                    BranchComparisonMode::MergeBase,
                ))
            } else {
                return;
            }
        };
        match found {
            Found::Open => {
                self.review.new_since = true;
                self.continue_new_since(cx);
            }
            Found::Saved(known) => {
                // A review whose words could not be kept is still the one on
                // screen, and the newer comparison is not its.
                if self.open_review(*known, window, cx) {
                    self.review.new_since = true;
                }
            }
            Found::New(request) => {
                // A branch with no review of its own gets one: the words in an
                // open editor reach the draft first, and a refusal keeps the
                // review on screen with its editor.
                if !matches!(
                    self.change_to_branch(request, Some(since), window, cx),
                    Ok(true)
                ) {
                    self.refocus_editor(cx);
                    cx.notify();
                }
            }
        }
    }

    /// The newest saved review of the branch `display` in `repository` that
    /// can be reopened, other than an earlier build's since-review.
    fn newest_review_of(&self, repository: &str, display: &str) -> Option<KnownReview> {
        self.reviews
            .known()
            .iter()
            .filter(|known| known.unopenable.is_none() && known.worktree.is_some())
            .filter(|known| match known.review.subject() {
                SavedSubject::Branch(saved) => {
                    saved.repository == repository
                        && saved.feature.name() == display
                        && saved.shape.as_ref().is_none_or(|shape| {
                            shape.preset != proofread_comparison::ReviewPreset::Since
                        })
                }
                SavedSubject::PullRequest(_) => false,
            })
            .max_by_key(|known| known.touched)
            .cloned()
    }

    /// The read of `branch` in the open repository.
    fn since_read(&self, branch: &str, cx: &App) -> Option<&SinceRead> {
        let local = self.local.read(cx);
        let repository = local.summary()?.id().as_str();
        self.since
            .reads
            .iter()
            .find(|read| read.key.repository == repository && read.key.branch == branch)
    }

    /// What `branch` (a full reference name) gained since the review of it
    /// that holds work, once [`Self::prepare_since`] has read it. `None` when
    /// it has no such review, or no read is in yet or it failed. While the
    /// branch is read again, the last read stands.
    ///
    /// This is the count a branch row shows as "3 new".
    pub(super) fn since_of(&self, branch: &str, cx: &App) -> Option<Since> {
        self.since_read(branch, cx)?.since()
    }

    /// *Review what's new* on `branch`: what the branch's *New since your last
    /// review* item does, from a row or a key. False when it gained nothing.
    pub(super) fn review_whats_new_of(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(since) = self.since_of(branch, cx).filter(|since| since.count > 0) else {
            return false;
        };
        self.picker = None;
        self.range_anchor = None;
        self.leave_resume(cx);
        let saved = proofread_workspace_store::SavedSince {
            from: since.head,
            commits: since.count,
            rewritten: since.rewritten,
            shown: true,
        };
        self.review_new_since(branch, saved, window, cx);
        true
    }

    /// The local branch with new commits whose review was touched last.
    pub(super) fn newest_updated_branch(&self, cx: &App) -> Option<String> {
        self.all_since(cx)
            .into_iter()
            .filter(|since| since.count > 0 && since.branch.starts_with("refs/heads/"))
            .max_by_key(|since| since.touched)
            .map(|since| since.branch)
    }

    /// The commits the local branches gained since their reviews, summed.
    pub(super) fn updated_total(&self, cx: &App) -> usize {
        self.all_since(cx)
            .iter()
            .filter(|since| since.branch.starts_with("refs/heads/"))
            .map(|since| since.count)
            .sum()
    }

    /// Every branch's [`Since`] of the open repository that is read for its
    /// tip and review as they are now: what the Review menu offers.
    pub(super) fn all_since(&self, cx: &App) -> Vec<Since> {
        let local = self.local.read(cx);
        let Some(repository) = local.summary().map(|summary| summary.id().as_str()) else {
            return Vec::new();
        };
        self.since
            .reads
            .iter()
            .filter(|read| read.key.repository == repository && read.current())
            .filter_map(SinceRead::since)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_reads_without_its_year() {
        // Noon UTC is 10 Dec in every time zone but the farthest.
        assert_eq!(day(1_765_368_000), "10 Dec");
    }
}
