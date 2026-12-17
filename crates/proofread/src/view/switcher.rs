//! Reviews in progress: the list of them, the switcher in the title bar and the
//! one path every way of changing the window's review goes through.
//!
//! The window shows one review at a time. A review that has a finding or a mark
//! on this device keeps a record of how to open it again ([`proofread_review_index`]),
//! and the sidebar, the title bar's switcher, the palette and a commit's
//! "Continue review" all choose from those records. Choosing one is
//! [`Proofread::replace_review`]: the open review's state is replaced as a unit
//! and the chosen review is opened the way a restart opens the one that was on
//! screen, at the revisions it was pinned to, so there is one way in and it is
//! the one a restart already tests.

use gpui_kit::component::Icon;
use proofread_review::ReviewKey;
use std::collections::BTreeMap;

use super::composer::WordsNotKept;
use super::*;
use crate::review_index;
use crate::review_state::{Facts, ReviewState, state_of};
use proofread_clock::Clock;
use proofread_review_index::{Covered, KnownReview, ReviewIndex};
use proofread_workspace_store::SavedSubject;

/// The review picker's headings, in the order it lists them.
const NEEDS_YOU: &str = "Needs you";
const STARTED: &str = "Started";
const OTHER_BRANCHES: &str = "Other branches, by last change";
const START: &str = "Start a review";

/// Said by the repository picker when a branch was chosen to review and there
/// is no repository to review it in.
const BRANCH_NEEDS_REPOSITORY: &str =
    "Reviewing a branch needs a repository. Open one here, then choose the branch again.";

/// Said by the repository picker when a branch was chosen to review and the
/// open repository has no default branch to review it against.
const BRANCH_NEEDS_A_DEFAULT_BRANCH: &str = "Reviewing a branch compares it with the \
     repository's default branch, and this repository has none. Open the repository \
     whose branches you mean here.";

/// How long a review that was opened and holds nothing written stays listed:
/// long enough to come back to, short enough that a glance is forgotten.
const SEEN_KEPT_SECONDS: i64 = 14 * 24 * 60 * 60;

/// The reviews this window knows work was done in, and which of them could not
/// be reopened.
#[derive(Default)]
pub(super) struct ReviewsState {
    index: Option<ReviewIndex>,
    /// Every review with a record, most recently touched first.
    items: Vec<KnownReview>,
    /// The record of the review on screen as last written, so a write is made
    /// only when something about it really changed.
    written: Option<KnownReview>,
    /// The review the title bar names: the last one on screen. Leaving it for
    /// the repository does not forget it; the title bar is the way back.
    current: Option<ReviewKey>,
    /// Why a review could not be reopened, until it is.
    failures: BTreeMap<ReviewKey, String>,
    /// Counts every change to the records, so what is worked out from them
    /// is worked out again only when they change.
    generation: u64,
}

impl ReviewsState {
    pub(super) fn beside(state: &StateStore) -> Self {
        let index = review_index::beside(state);
        let mut items = index.all();
        review_index::order(&mut items);
        Self {
            failures: items
                .iter()
                .filter_map(|known| Some((known.key(), known.unopenable.clone()?)))
                .collect(),
            items,
            index: Some(index),
            ..Self::default()
        }
    }

    /// Every review with a record.
    pub(super) fn known(&self) -> &[KnownReview] {
        &self.items
    }

    /// Which change of the records this is.
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn fail(&mut self, key: ReviewKey, reason: String) {
        self.failures.insert(key, reason);
    }

    pub(super) fn reopened(&mut self, key: &ReviewKey) {
        self.failures.remove(key);
    }

    fn remember(&mut self, known: KnownReview) {
        self.items.retain(|item| item.key() != known.key());
        self.items.push(known);
        review_index::order(&mut self.items);
        self.generation += 1;
    }
}

/// "1 needs you", "2 need you".
fn needs_you(count: usize) -> String {
    format!("{count} {} you", if count == 1 { "needs" } else { "need" })
}

/// One review as the lists show it.
pub(super) struct ReviewEntry {
    /// The review itself: the source that supplied it and its identity there.
    /// Both halves name its row, so two repositories' `main..topic` are two
    /// reviews rather than one.
    pub(super) key: ReviewKey,
    pub(super) known: KnownReview,
    /// Whether it is the review the window is showing, or bringing back.
    pub(super) on_screen: bool,
    /// Why it could not be reopened, when it could not.
    pub(super) failure: Option<String>,
    /// Where it stands, in one word.
    pub(super) state: Option<ReviewState>,
}

impl ReviewEntry {
    /// What the row says after the name and its state: why it cannot be
    /// opened, or when the reviewer last touched it.
    pub(super) fn detail(&self, now: i64) -> String {
        let age = proofread_clock::relative(now, self.known.touched);
        match &self.failure {
            Some(reason) => format!("could not be reopened: {reason} · {age}"),
            None => review_index::detail(&self.known, now).unwrap_or(age),
        }
    }

    /// "1 finding", "2 findings": the private findings not yet sent, said
    /// right after the state, before the detail.
    pub(super) fn findings(&self) -> Option<String> {
        match self.known.unsent {
            0 => None,
            1 => Some("1 finding".to_owned()),
            count => Some(format!("{count} findings")),
        }
    }

    /// The address of the pull request this review is of, when it is one.
    pub(super) fn pull_request_address(&self) -> Option<String> {
        match self.known.review.subject() {
            SavedSubject::PullRequest(pull) => Some(pull.address.clone()),
            SavedSubject::Branch(_) => None,
        }
    }
}

impl Proofread {
    /// Keep the records beside the other private files of `store`.
    pub(super) fn open_review_records(&mut self, store: &StateStore) {
        let generation = self.reviews.generation + 1;
        self.reviews = ReviewsState::beside(store);
        self.reviews.generation = generation;
    }

    /// The review on screen, or the one being brought back.
    fn open_review_key(&self, cx: &App) -> Option<ReviewKey> {
        self.shown_scope(cx)
            .or_else(|| self.resume_scope())
            .map(|scope| scope.key)
    }

    /// Whether a review is on screen: the window is in its review view.
    pub(super) fn reviewing(&self, cx: &App) -> bool {
        self.open_review_key(cx).is_some()
    }

    /// The reviews in progress, most recently touched first: those with a
    /// finding or a mark on this device, those opened in the last
    /// [`SEEN_KEPT_SECONDS`] with nothing written, the one on screen, and any
    /// that could not be reopened.
    pub(super) fn review_entries(&self, cx: &App) -> Vec<ReviewEntry> {
        let open = self.open_review_key(cx);
        let now = Clock::now(cx);
        // With coverage Off there are no counters anywhere, including what an
        // earlier run wrote down for a review that is not on screen.
        let counted = self.review.coverage.mode().is_shown();
        self.reviews
            .items
            .iter()
            .filter_map(|known| {
                let key = known.key();
                let on_screen = open.as_ref() == Some(&key);
                let failure = self.reviews.failures.get(&key).cloned();
                let seen_lately = now - known.touched <= SEEN_KEPT_SECONDS;
                (known.work || seen_lately || on_screen || failure.is_some()).then(|| ReviewEntry {
                    key,
                    known: KnownReview {
                        covered: known.covered.clone().filter(|_| counted),
                        ..known.clone()
                    },
                    on_screen,
                    failure,
                    state: state_of(Facts {
                        opened: true,
                        newer: self.moved_on(known, cx),
                        requested: false,
                        unsent: known.unsent,
                        sent: known.sent,
                    }),
                })
            })
            .collect()
    }

    /// How many reviews ask something of the reviewer: those whose branch moved
    /// and the pull requests that ask for their review.
    fn needs_you_count(&self, cx: &App) -> usize {
        self.review_entries(cx)
            .iter()
            .filter(|entry| entry.state.is_some_and(ReviewState::asks_for_you))
            .count()
            + self.waiting_reviews(cx).len()
    }

    /// Whether the branch a review is of has moved past the revision it was
    /// read at, as far as the open repository's refs say. A pull request's
    /// newer revision is only known once it is opened and checked.
    fn moved_on(&self, known: &KnownReview, cx: &App) -> bool {
        let SavedSubject::Branch(branch) = known.review.subject() else {
            return false;
        };
        let local = self.local.read(cx);
        if local
            .summary()
            .is_none_or(|summary| summary.id().as_str() != branch.repository)
        {
            return false;
        }
        local.catalog().is_some_and(|catalog| {
            catalog
                .refs()
                .iter()
                .find(|tip| tip.display() == branch.feature.name())
                .is_some_and(|tip| tip.oid() != branch.feature.id())
        })
    }

    /// The review the title bar names, with its record.
    pub(super) fn named_review(&self) -> Option<&KnownReview> {
        let key = self.reviews.current.as_ref()?;
        self.reviews.items.iter().find(|known| &known.key() == key)
    }

    /// Write what is known of the review on screen: how to open it again, what
    /// there is of it on this device and how far the reviewer got.
    ///
    /// Called wherever that may have moved: the reader's place, a finding, a
    /// mark. Nothing is written when nothing changed.
    pub(super) fn keep_review_record(&mut self, cx: &mut Context<Self>) {
        if self.review.resume.is_some() || self.shown_scope(cx).is_none() {
            return;
        }
        let Some(saved) = self.current_saved_review(cx) else {
            return;
        };
        let local = self.local.read(cx);
        // A path on another host is kept as it is: it is not a path here, and
        // making it absolute here would mean the working directory of this
        // machine.
        let host = local.host().alias().map(|alias| alias.as_str().to_owned());
        let worktree = local.summary().map(|summary| {
            if host.is_some() {
                summary.path().to_path_buf()
            } else {
                std::path::absolute(summary.path()).unwrap_or_else(|_| summary.path().to_path_buf())
            }
        });
        let work = self
            .review
            .findings
            .draft()
            .is_some_and(|draft| !draft.findings().is_empty())
            || self
                .review
                .coverage
                .record()
                .is_some_and(|record| !record.marks().is_empty());
        let unsent = self
            .review
            .findings
            .standings()
            .values()
            .filter(|standing| !standing.was_sent())
            .count();
        let sent = self
            .review
            .findings
            .ledger()
            .records()
            .iter()
            .any(|record| record.is_sent());
        let covered = self.review.coverage.progress().map(|progress| Covered {
            reviewed: progress.reviewed,
            files: progress.files,
            phrase: progress.phrase(),
        });
        let mut known = KnownReview {
            review: saved,
            worktree,
            host,
            touched: 0,
            work,
            unsent,
            sent,
            covered,
            unopenable: None,
        };
        let key = known.key();
        self.reviews.current = Some(key.clone());
        // What is on file for this review: what was last written for it, or the
        // record a restart or a switch found. Reading a review again changes
        // nothing about it, so it is not touched.
        let previous = self
            .reviews
            .written
            .clone()
            .filter(|written| written.key() == key)
            .or_else(|| {
                self.reviews
                    .items
                    .iter()
                    .find(|item| item.key() == key)
                    .cloned()
            });
        if let Some(previous) = previous {
            known.touched = previous.touched;
            if previous == known {
                self.reviews.written = Some(previous);
                return;
            }
        }
        known.touched = Clock::now(cx);
        if let Some(index) = &self.reviews.index {
            // A record that cannot be written leaves the review unlisted after
            // a restart; nothing in the session depends on it.
            let _ = index.save(&known);
        }
        self.reviews.written = Some(known.clone());
        self.reviews.remember(known);
        cx.notify();
    }

    /// Replace the window's review with `known`, at the revisions it was pinned
    /// to.
    ///
    /// This is the one path by which the window changes review: the switcher,
    /// the sidebar, the palette, "Continue review" and a retry all arrive here.
    /// The words in an open editor are kept with the review being left first:
    /// when they cannot be, nothing changes and the reviewer stays in that
    /// review, its editor and its focus, and the caller must not go on. Once
    /// they are, what belonged to the review being left goes with it and the
    /// new review is opened as a restart opens the one that was on screen, so
    /// it reads the pinned revisions and nothing newer.
    pub(super) fn replace_review(
        &mut self,
        known: KnownReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool, WordsNotKept> {
        if known.unopenable.is_some()
            || matches!(known.review.subject(), SavedSubject::Branch(_))
                && known_location(&known).is_none()
        {
            // Nothing is opened: a caller must not treat the destination as the
            // one on screen, and the review it is reading is untouched.
            return Ok(false);
        }
        // Leaving is one fallible step, and it comes before the destination is
        // chosen in any way: the source, the records, the persisted destination
        // and the reader are as they were when the words did not reach the
        // draft.
        self.detach_review(window, cx)?;
        // A branch review is read in the repository, so choosing one while a
        // pull request is on screen enters the repository first: the checkout
        // opened below then reads the branch review in it, rather than asking a
        // source that only lists pull requests for a comparison it cannot show.
        if matches!(known.review.subject(), SavedSubject::Branch(_)) {
            self.select_repository_source(window, cx);
        }
        let key = known.key();
        self.name_filter
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.reviews.reopened(&key);
        self.reviews.current = Some(key);
        // The review is the most recently touched from now on.
        let mut touched = known.clone();
        touched.touched = Clock::now(cx);
        if let Some(index) = &self.reviews.index {
            let _ = index.save(&touched);
        }
        self.reviews.written = None;
        self.reviews.remember(touched);
        // Whatever the window showed belonged to the review that was left.
        self.selected = None;
        self.observed_repository = None;
        let location = known_location(&known);
        // One attachment: the empty review a destination has, the review being
        // brought back at its pinned revisions, then the reader's inputs for
        // whichever of them it is.
        self.attach_destination(Some((known, location.clone())), cx);
        // A restart reopens this review from now on, not the one that was left.
        self.persist_workspace(cx);
        if let Some(location) = location {
            let remote = matches!(location, RepositoryLocation::Remote(_));
            self.local
                .update(cx, |local, cx| local.open_location(location, cx));
            // A remote checkout is saved as soon as it is being opened, so a
            // host that cannot be reached keeps it for the next start.
            if remote {
                self.persist_workspace(cx);
            }
        }
        self.history_focus.focus(window, cx);
        cx.notify();
        Ok(true)
    }

    /// Open the review `known`, or leave the editor's words where they are when
    /// they cannot be kept.
    ///
    /// Returns whether the review was opened; when it was not, the editor's
    /// words and the keyboard stay where they were.
    pub(super) fn open_review(
        &mut self,
        known: KnownReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.replace_review(known, window, cx) {
            Ok(opened) => opened,
            Err(_) => {
                // The picker may close; the words and the keyboard do not move.
                self.picker = None;
                self.focus_composer(window, cx);
                cx.notify();
                false
            }
        }
    }

    /// Close what belonged to the review on screen, once its words are already
    /// with the draft.
    pub(super) fn end_review_surfaces_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.account = None;
        self.close_narrow_list(window, cx);
        window.close_all_dialogs(cx);
        self.cancel_update();
        self.local.update(cx, |local, _| {
            local.cancel_branch();
            local.cancel_commit();
        });
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        self.leave_follow_scope();
        self.keep_forge_through_restore = false;
        self.pending_ref_tip = None;
        self.history_notice = None;
        self.local_description = None;
        self.local_outcome = None;
    }

    /// Choose a review by its identity, as a list does: the source it came from
    /// as well as the review inside it, so choosing the `main..topic` of one
    /// repository never opens the same branch names of another.
    pub(super) fn switch_review(
        &mut self,
        key: &ReviewKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(known) = self
            .reviews
            .items
            .iter()
            .find(|known| &known.key() == key)
            .cloned()
        else {
            return;
        };
        self.open_review(known, window, cx);
    }

    /// Return to the repository's own history, leaving the review on screen
    /// behind. The title bar still names it and is the way back.
    ///
    /// Leaving is one fallible step and arriving is one projection: if the
    /// words in an open composer cannot be kept, the review, its editor and
    /// its focus stay as they were and the reason is shown.
    pub(super) fn back_to_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reviewing(cx) || self.local.read(cx).summary().is_none() {
            return;
        }
        // Leaving the review on screen is one fallible step: a branch review
        // returns to the commit it was opened from, a pull request to the
        // repository's own history. Its words reach the draft first; when they
        // cannot, the review, its editor and its focus stay as they were and
        // the reason is shown.
        let left_branch_review = self.review.branch.is_some();
        let left = if left_branch_review {
            self.close_branch_review(window, cx)
        } else {
            // The repository is this visit's destination: the review lets go of
            // everything it put on screen before the source changes, and the
            // projection of the destination is part of the same step.
            match self.change_source(ActiveSource::Local, window, cx) {
                Ok(()) => {
                    // The repository's own history is what is shown, at a
                    // comparison, as it was before the review was entered.
                    self.select_first_local(cx);
                    Ok(())
                }
                Err(reason) => Err(reason),
            }
        };
        if left.is_err() {
            self.picker = None;
            self.focus_composer(window, cx);
            cx.notify();
            return;
        }
        if left_branch_review {
            // The commit the review came from is shown in the review being
            // attached, with none of the branch review's own inputs.
            self.attach_destination(None, cx);
        }
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    /// Return to the review the title bar names.
    pub(super) fn return_to_named_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reviewing(cx) {
            self.detail_focus.focus(window, cx);
            return;
        }
        if let Some(known) = self.named_review().cloned() {
            self.open_review(known, window, cx);
        }
    }

    /// The review in progress a commit belongs to, if one does.
    ///
    /// A commit belongs to a review when it is one of the commits the review's
    /// feature adds to its target: reachable from the pinned feature tip, and
    /// not from the pinned target tip, among the commits the history holds.
    pub(super) fn review_of_commit(&self, oid: &str, cx: &App) -> Option<ReviewEntry> {
        let entries = self.local.read(cx).history_entries();
        let parents: BTreeMap<&str, &[String]> = entries
            .iter()
            .map(|entry| (entry.oid(), entry.parents()))
            .collect();
        let reachable = |from: &str| -> std::collections::BTreeSet<String> {
            let mut seen = std::collections::BTreeSet::new();
            let mut pending = vec![from.to_owned()];
            while let Some(next) = pending.pop() {
                if !seen.insert(next.clone()) {
                    continue;
                }
                if let Some(parents) = parents.get(next.as_str()) {
                    pending.extend(parents.iter().cloned());
                }
            }
            seen
        };
        self.review_entries(cx).into_iter().find(|entry| {
            let (base, head) = match entry.known.review.subject() {
                SavedSubject::Branch(branch) => (branch.target.id(), branch.feature.id()),
                SavedSubject::PullRequest(pull) => (pull.base.as_str(), pull.head.as_str()),
            };
            !entry.on_screen && reachable(head).contains(oid) && !reachable(base).contains(oid)
        })
    }

    /// The review "Continue review" would open from the commit on screen.
    pub(super) fn continuing_review(&self, cx: &App) -> Option<ReviewEntry> {
        let Some(SelectedEntry::Local(description)) = self.selected_entry(cx) else {
            return None;
        };
        self.review_of_commit(description.metadata().id(), cx)
    }

    /// Open the review the commit on screen belongs to.
    pub(super) fn continue_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.continuing_review(cx) {
            self.open_review(entry.known, window, cx);
        }
    }

    /// "2 new commits": how far the branch of `known` is past the revision the
    /// review was read at, when the branch only gained commits and the count is
    /// read.
    fn new_commits_of(&self, known: &KnownReview, cx: &App) -> Option<String> {
        let SavedSubject::Branch(saved) = known.review.subject() else {
            return None;
        };
        let local = self.local.read(cx);
        if local.summary()?.id().as_str() != saved.repository {
            return None;
        }
        let tip = local
            .catalog()?
            .refs()
            .iter()
            .find(|tip| tip.display() == saved.feature.name())?;
        let since = self.since_of(tip.name(), cx)?;
        (since.head == saved.feature.id()
            && since.tip == tip.oid()
            && !since.rewritten
            && since.count > 0)
            .then(|| {
                format!(
                    "{} new {}",
                    since.count,
                    if since.count == 1 {
                        "commit"
                    } else {
                        "commits"
                    }
                )
            })
    }

    /// The review picker's rows: what asks for the reviewer first (a review
    /// whose branch moved, a pull request that asks for their review), then
    /// the reviews they started, then the repository's other branches by when
    /// they last changed, then the two ways to start a review of anything else.
    ///
    /// No row counts marked files: each says, in one word, where it stands.
    pub(super) fn review_rows(&self, cx: &App) -> Vec<PickerRow> {
        let now = Clock::now(cx);
        let entries = self.review_entries(cx);
        let badge = |state: ReviewState| Badge {
            words: state.words().to_owned(),
            loud: state.asks_for_you(),
        };
        // The state, then the findings not sent: "Drafting · 1 finding".
        let entry_badge = |entry: &ReviewEntry| -> Option<Badge> {
            if entry.failure.is_some() {
                return None;
            }
            let state = entry.state.map(badge);
            // A review whose branch moved says how far, first: "2 new
            // commits · Updated · 1 finding".
            let state = match (self.new_commits_of(&entry.known, cx), state) {
                (Some(new), Some(state)) => Some(Badge {
                    words: format!("{new} · {}", state.words),
                    ..state
                }),
                (Some(new), None) => Some(Badge {
                    words: new,
                    loud: false,
                }),
                (None, state) => state,
            };
            let Some(findings) = entry.findings() else {
                return state;
            };
            Some(match state {
                Some(state) => Badge {
                    words: format!("{} · {findings}", state.words),
                    ..state
                },
                None => Badge {
                    words: findings,
                    loud: false,
                },
            })
        };
        let entry_row = |entry: &ReviewEntry| PickerRow {
            id: review_choice_id(&entry.key),
            label: review_index::name(&entry.known),
            selected: entry.on_screen,
            hint: Some(entry.detail(now)),
            group: Some(if entry.state.is_some_and(ReviewState::asks_for_you) {
                NEEDS_YOU
            } else {
                STARTED
            }),
            // A review that cannot be reopened says why, not where it stood.
            badge: entry_badge(entry),
            choice: PickerChoice::Review(entry.key.clone()),
        };
        let mut needs: Vec<PickerRow> = self
            .waiting_status_row(cx)
            .into_iter()
            .map(|row| PickerRow {
                group: Some(NEEDS_YOU),
                ..row
            })
            .collect();
        let mut started: Vec<PickerRow> = Vec::new();
        for entry in &entries {
            let row = entry_row(entry);
            if row.group == Some(NEEDS_YOU) {
                needs.push(row);
            } else {
                started.push(row);
            }
        }
        needs.extend(
            self.waiting_reviews(cx)
                .into_iter()
                .map(|review| PickerRow {
                    id: format!("proofread-waiting-choice/{}", review.number()),
                    label: format!("#{} {}", review.number(), review.title()),
                    selected: false,
                    hint: Some(review.author().to_owned()),
                    group: Some(NEEDS_YOU),
                    badge: Some(badge(ReviewState::Requested)),
                    choice: PickerChoice::WaitingPullRequest(review.url().to_owned()),
                }),
        );
        let mut rows = needs;
        rows.extend(started);
        rows.extend(self.branch_rows_to_review(&entries, now, cx));
        rows.extend([
            PickerRow {
                id: "proofread-review-start/pull-request".to_owned(),
                label: "Review a pull request by its address…".to_owned(),
                selected: false,
                hint: None,
                group: Some(START),
                badge: None,
                choice: PickerChoice::Run("review-pull-request"),
            },
            PickerRow {
                id: "proofread-review-start/branches".to_owned(),
                label: "Compare any two branches…".to_owned(),
                selected: false,
                hint: None,
                group: Some(START),
                badge: None,
                choice: PickerChoice::Run("compare-branches"),
            },
        ]);
        rows
    }

    /// The open repository's local branches that no review was started for,
    /// most recently changed first, each to be reviewed against the default
    /// branch.
    fn branch_rows_to_review(&self, entries: &[ReviewEntry], now: i64, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let Some(catalog) = local.catalog() else {
            return Vec::new();
        };
        let Some(target) = catalog
            .default_branch()
            .and_then(|name| catalog.refs().iter().find(|tip| tip.name() == name))
        else {
            return Vec::new();
        };
        let started = |tip: &proofread_git::RefTip| {
            entries
                .iter()
                .any(|entry| match entry.known.review.subject() {
                    SavedSubject::Branch(branch) => {
                        branch.feature.name() == tip.display()
                            && branch.target.name() == target.display()
                    }
                    SavedSubject::PullRequest(_) => false,
                })
        };
        catalog
            .branch_activity()
            .iter()
            .filter(|activity| !started(activity.tip()))
            .map(|activity| {
                let tip = activity.tip();
                let age = proofread_clock::relative(now, activity.committed_seconds());
                let hint = match activity.ahead() {
                    Some(1) => format!("1 commit ahead of {} · {age}", target.display()),
                    Some(ahead) => {
                        format!("{ahead} commits ahead of {} · {age}", target.display())
                    }
                    None => age,
                };
                PickerRow {
                    id: format!("proofread-branch-choice/{}", tip.name()),
                    label: tip.display().to_owned(),
                    selected: false,
                    hint: Some(hint),
                    group: Some(OTHER_BRANCHES),
                    badge: None,
                    choice: PickerChoice::ReviewBranch(tip.clone()),
                }
            })
            .collect()
    }

    /// Review a branch against the repository's default branch: the review
    /// already started for that pair when there is one, else a new one read
    /// from the merge base, as Compare branches would.
    ///
    /// A branch is read in the repository, whatever review was on screen: a
    /// pull request's review is left for the repository, as its own place in
    /// the title bar leaves one, so that choosing a row under **Other
    /// branches** always shows the comparison the row promises. A branch that
    /// cannot be reviewed, because no repository is open to review it in, keeps
    /// the picker up with the reason and the way to open one.
    pub(super) fn review_branch(
        &mut self,
        feature: proofread_git::RefTip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match self.branch_review_target(cx) {
            Ok(target) => target,
            Err(reason) => {
                // Nothing was opened, so the picker stays: the repository is
                // what has to be chosen first, and it says why.
                self.open_picker_because(PickerKind::Repository, Some(reason), window, cx);
                return;
            }
        };
        let existing = self.review_entries(cx).into_iter().find(|entry| {
            matches!(
                entry.known.review.subject(),
                SavedSubject::Branch(branch)
                    if branch.feature.name() == feature.display()
                        && branch.target.name() == target.display()
            )
        });
        if let Some(entry) = existing {
            self.open_review(entry.known, window, cx);
            return;
        }
        if self.enter_repository_for_review(window, cx).is_err() {
            // Nothing was opened: the pull request, its editor and its focus
            // stay as they were, and the branch is not started.
            self.focus_composer(window, cx);
            cx.notify();
            return;
        }
        // The repository is now what the window shows, so the comparison is the
        // visit's destination: it is read where the empty review was attached,
        // without keeping the pull request's words a second time.
        self.show_branch(Self::branch_request(&target, &feature), cx);
    }

    /// The default branch the open repository reviews a branch against, with
    /// its tip, so what is compared is the branch as it is now; or why no
    /// branch can be reviewed here.
    fn branch_review_target(&self, cx: &App) -> Result<proofread_git::RefTip, &'static str> {
        let local = self.local.read(cx);
        let Some(catalog) = local.catalog() else {
            return Err(BRANCH_NEEDS_REPOSITORY);
        };
        let Some(default) = catalog.default_branch() else {
            return Err(BRANCH_NEEDS_A_DEFAULT_BRANCH);
        };
        catalog
            .refs()
            .iter()
            .find(|tip| tip.name() == default)
            .cloned()
            .ok_or(BRANCH_NEEDS_A_DEFAULT_BRANCH)
    }

    /// Show the repository rather than the review on screen, so a branch
    /// comparison can be read in it.
    ///
    /// A pull request is read in a source of its own: its surfaces, its draft
    /// and its record on this device belong to it, not to the branch whose
    /// comparison comes next. Leaving it is what the repository's own place in
    /// the title bar does; the branch review itself is started by the caller.
    ///
    /// Returns whether the repository is now on screen. When the words in an
    /// open composer cannot be kept, the pull request, its editor and its focus
    /// are as they were and the caller must not start the branch.
    pub(super) fn enter_repository_for_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        // Showing the repository is the same visit as any other source change:
        // the words come first, the review being read lets go of everything it
        // put on screen, and the repository is entered with the destination's
        // own inputs. The branch comparison itself is the caller's next step.
        self.change_source(ActiveSource::Local, window, cx)?;
        self.select_first_local(cx);
        Ok(())
    }

    /// The review's place in the title bar: its name returns to the review the
    /// window has open, and its chevron lists the others.
    ///
    /// It names the review and nothing else: how many files carry a mark is the
    /// file list's business, not the way around the application's.
    pub(super) fn render_review_switcher(&self, cx: &mut Context<Self>) -> AnyElement {
        let named = self.named_review().map(review_index::short_name);
        // With no review named, the picker still lists the ways to start one
        // (a pull request needs no repository), so the chevron is always there.
        let waiting = self.needs_you_count(cx);
        // Branches that moved past a review are "N updated" by the commits
        // they gained; a pull request asking for the reviewer says it needs
        // them.
        let updated = self.updated_total(cx);
        let status = if self.waiting_reviews(cx).is_empty() && updated > 0 {
            Some(format!("{updated} updated"))
        } else if waiting > 0 {
            Some(needs_you(waiting))
        } else {
            None
        };
        let choose = Button::new("proofread-review-switch")
            .ghost()
            .tooltip("Switch review")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.run_command("switch-review", window, cx);
            }));
        let Some(name) = named else {
            return choose
                .label(status.map_or_else(|| "Reviews".to_owned(), |s| format!("Reviews · {s}")))
                .dropdown_caret(true)
                .flex_shrink_0()
                .into_any_element();
        };
        let choose = match status {
            Some(status) => choose
                .accessibility_label(format!("Switch review · {status}"))
                .label(status)
                .dropdown_caret(true),
            None => choose
                .icon(Icon::new(IconName::ChevronDown))
                .accessibility_label("Switch review"),
        };
        let reviewing = self.reviewing(cx);
        let go = Button::new("proofread-titlebar-review")
            .ghost()
            .icon(IconName::FileText)
            // A commit's subject names its review and is not bounded: it
            // truncates, and the tooltip and accessible name keep all of it.
            .min_w(rems(2.))
            .max_w(rems(20.))
            .label(name.clone())
            .accessibility_label(format!("Review {name}"))
            .selected(reviewing)
            .tooltip(if reviewing {
                name.clone()
            } else {
                format!("{name}\nReturn to this review, at the revisions it was pinned to")
            })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.return_to_named_review(window, cx);
            }));
        place_control("proofread-review-switcher", "Review", go, choose, 2., cx)
    }
}

/// The identity of the review picker's row for `key`: both halves of the key,
/// so the same branch names read in two repositories are two rows, each keeping
/// its own identity however the list is ordered.
///
/// The source is length-prefixed, so the two halves are written one way only
/// however either of them uses `/`: no two reviews can be spelled the same way.
fn review_choice_id(key: &ReviewKey) -> String {
    let source = key.source().as_str();
    format!(
        "proofread-review-choice/{}:{}/{}",
        source.len(),
        source,
        key.review().as_str()
    )
}

/// Where a known review's checkout is: on this machine, or on the host its
/// record names. A record whose host and repository disagree has none, so its
/// path is never opened on the wrong machine.
fn known_location(known: &KnownReview) -> Option<RepositoryLocation> {
    let worktree = known.worktree.as_deref()?;
    let repository = match known.review.subject() {
        SavedSubject::Branch(branch) => branch.repository.clone(),
        // A pull request's record keeps no repository identity, only the host
        // its checkout is on, so the identity is that host's.
        SavedSubject::PullRequest(_) => known
            .host
            .as_deref()
            .map_or_else(String::new, |host| format!("ssh://{host}/")),
    };
    RepositoryLocation::saved(&repository, known.host.as_deref(), worktree)
}

#[cfg(test)]
mod location_tests {
    use super::*;
    use proofread_workspace_store::{SavedPlace, SavedPullRequest, SavedReview};

    fn pull_request_record(host: Option<&str>) -> KnownReview {
        KnownReview {
            review: SavedReview::new(
                SavedSubject::PullRequest(SavedPullRequest {
                    provider: "github".to_owned(),
                    address: "https://github.com/o/r/pull/1".to_owned(),
                    title: "A change".to_owned(),
                    base: "a".to_owned(),
                    head: "b".to_owned(),
                    draft_source: "forge/github".to_owned(),
                    draft_review: "o/r#1".to_owned(),
                }),
                SavedPlace::default(),
            )
            .expect("a review"),
            worktree: Some(std::path::PathBuf::from("/srv/app")),
            host: host.map(str::to_owned),
            touched: 1,
            work: true,
            unsent: 0,
            sent: false,
            covered: None,
            unopenable: None,
        }
    }

    /// The picker places a pull request's checkout on its host, as startup does.
    #[test]
    fn a_pull_request_record_with_a_host_keeps_its_host() {
        let remote = known_location(&pull_request_record(Some("dev"))).expect("a location");
        assert_eq!(remote.host(), Some("dev"));
        assert_eq!(remote.path(), std::path::Path::new("/srv/app"));
        let local = known_location(&pull_request_record(None)).expect("a location");
        assert_eq!(local.host(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::{needs_you, review_choice_id};
    use proofread_review_id::{ReviewId, ReviewKey, ReviewSourceId, branch_draft_key};

    #[test]
    fn the_count_of_reviews_that_need_you_agrees_in_number() {
        assert_eq!(needs_you(1), "1 needs you");
        assert_eq!(needs_you(2), "2 need you");
    }

    /// The same branch names read in two repositories are two rows, and each row
    /// keeps the review as the picker shows it.
    #[test]
    fn a_review_row_names_its_repository_as_well_as_its_branches() {
        let one = review_choice_id(&branch_draft_key("/work/one/.git", "main", "topic"));
        let two = review_choice_id(&branch_draft_key("/work/two/.git", "main", "topic"));
        assert_eq!(
            one,
            "proofread-review-choice/18:git//work/one/.git/git/branch/main..topic"
        );
        assert_ne!(one, two, "two repositories are two rows");
    }

    /// A `/` in either half does not put the boundary elsewhere: each key is
    /// written one way, and never another key's way.
    #[test]
    fn no_two_reviews_are_spelled_the_same_way() {
        let of = |source: &str, review: &str| {
            review_choice_id(&ReviewKey::new(
                ReviewSourceId::new(source),
                ReviewId::new(review),
            ))
        };
        assert_ne!(of("git/a/b", "12"), of("git/a", "b/12"));
        assert_ne!(of("git/a", "1/12"), of("git/a/1", "12"));
    }
}
