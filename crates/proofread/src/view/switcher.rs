//! Reviews in progress: the list of them, the switcher in the title bar and the
//! one path every way of changing the window's review goes through.
//!
//! The window shows one review at a time. A review that has a finding or a mark
//! on this device keeps a record of how to open it again ([`crate::review_index`]),
//! and the sidebar, the title bar's switcher, the palette and a commit's
//! "Continue review" all choose from those records. Choosing one is
//! [`Proofread::replace_review`]: the open review's state is replaced as a unit
//! and the chosen review is opened the way a restart opens the one that was on
//! screen, at the revisions it was pinned to, so there is one way in and it is
//! the one a restart already tests.

use gpui_kit::component::Icon;
use proofread_review::ReviewKey;
use std::collections::BTreeMap;

use super::*;
use crate::clock::{self, Clock};
use crate::review_index::{Covered, KnownReview, ReviewIndex};
use crate::state::SavedSubject;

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
}

impl ReviewsState {
    pub(super) fn beside(state: &StateStore) -> Self {
        let index = ReviewIndex::beside(state);
        let items = index.all();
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

    pub(super) fn fail(&mut self, key: ReviewKey, reason: String) {
        self.failures.insert(key, reason);
    }

    pub(super) fn reopened(&mut self, key: &ReviewKey) {
        self.failures.remove(key);
    }

    fn remember(&mut self, known: KnownReview) {
        self.items.retain(|item| item.key() != known.key());
        self.items.push(known);
        self.items.sort_by(|a, b| {
            b.touched
                .cmp(&a.touched)
                .then_with(|| a.short_name().cmp(&b.short_name()))
        });
    }
}

/// One review as the lists show it.
pub(super) struct ReviewEntry {
    /// The review's own identity, the tail of every element id.
    pub(super) id: String,
    pub(super) known: KnownReview,
    /// Whether it is the review the window is showing, or bringing back.
    pub(super) on_screen: bool,
    /// Why it could not be reopened, when it could not.
    pub(super) failure: Option<String>,
}

impl ReviewEntry {
    /// What the row says after the name: why it cannot be opened, or how far
    /// the reviewer got and when they last touched it.
    pub(super) fn detail(&self, now: i64) -> String {
        let age = clock::relative(now, self.known.touched);
        match (&self.failure, &self.known.covered) {
            (Some(reason), _) => format!("could not be reopened: {reason} · {age}"),
            (None, Some(covered)) => format!("{} · {age}", covered.phrase),
            (None, None) => age,
        }
    }

    /// The address of the pull request this review is of, when it is one.
    pub(super) fn pull_request_address(&self) -> Option<String> {
        match self.known.review.subject() {
            SavedSubject::PullRequest(pull) => Some(pull.address.clone()),
            SavedSubject::Branch(_) => None,
        }
    }

    /// The row's accessible name.
    pub(super) fn words(&self, now: i64) -> String {
        format!("{} · {}", self.known.name(), self.detail(now))
    }
}

impl Proofread {
    /// Keep the records beside the other private files of `store`.
    pub(super) fn open_review_records(&mut self, store: &StateStore) {
        self.reviews = ReviewsState::beside(store);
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
    /// finding or a mark on this device, the one on screen, and any that could
    /// not be reopened.
    pub(super) fn review_entries(&self, cx: &App) -> Vec<ReviewEntry> {
        let open = self.open_review_key(cx);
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
                (known.work || on_screen || failure.is_some()).then(|| ReviewEntry {
                    id: key.review().as_str().to_owned(),
                    known: KnownReview {
                        covered: known.covered.clone().filter(|_| counted),
                        ..known.clone()
                    },
                    on_screen,
                    failure,
                })
            })
            .collect()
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
        let worktree = self.local.read(cx).summary().map(|summary| {
            std::path::absolute(summary.path()).unwrap_or_else(|_| summary.path().to_path_buf())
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
        let covered = self.review.coverage.progress().map(|progress| Covered {
            reviewed: progress.reviewed,
            files: progress.files,
            phrase: progress.phrase(),
        });
        let mut known = KnownReview {
            review: saved,
            worktree,
            touched: 0,
            work,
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
    /// What belonged to the review being left goes with it: its dialogs, its
    /// pending update and requests, its notices, its selection and the reader's
    /// place all end here, and the new review is opened as a restart opens the
    /// one that was on screen, so it reads the pinned revisions and nothing newer.
    pub(super) fn replace_review(
        &mut self,
        known: KnownReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if known.unopenable.is_some()
            || matches!(known.review.subject(), SavedSubject::Branch(_)) && known.worktree.is_none()
        {
            return;
        }
        let key = known.key();
        self.end_review_surfaces(window, cx);
        self.review.replace(cx);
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
        self.detail.update(cx, |detail, cx| {
            detail.set_updated_paths(Default::default(), cx);
            detail.clear(cx)
        });
        self.observed_repository = None;
        self.begin_resume(known.review.clone(), known.worktree.clone(), cx);
        // A restart reopens this review from now on, not the one that was left.
        self.persist_workspace(cx);
        if let Some(worktree) = known.worktree {
            self.local.update(cx, |local, cx| local.open(worktree, cx));
        }
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    /// Close what belonged to the review on screen: the dialogs over it, the
    /// work in flight for it and what the window says about it.
    fn end_review_surfaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Words typed in a composer are kept with the draft of the review being
        // left, which is about to be replaced.
        self.keep_composer_words(cx);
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

    /// Choose a review by its identity, as a list does.
    pub(super) fn switch_review(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(known) = self
            .reviews
            .items
            .iter()
            .find(|known| known.key().review().as_str() == id)
            .cloned()
        else {
            return;
        };
        self.replace_review(known, window, cx);
    }

    /// Return to the repository's own history, leaving the review on screen
    /// behind. The title bar still names it and is the way back.
    pub(super) fn back_to_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reviewing(cx) || self.local.read(cx).summary().is_none() {
            return;
        }
        self.leave_resume(cx);
        self.end_review_surfaces(window, cx);
        if self.review.branch.is_some() {
            self.close_branch_review(cx);
        } else {
            self.select_repository_source(window, cx);
        }
        self.review.replace(cx);
        // The new review state has no draft, and it has none to be stale: the
        // detail region still holds the findings of the review that was left
        // until it is told, and a commit would show that review's Finding button.
        self.push_findings(cx);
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
            self.replace_review(known, window, cx);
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
            self.replace_review(entry.known, window, cx);
        }
    }

    /// The picker's rows: the reviews in progress, each with its total.
    pub(super) fn review_rows(&self, cx: &App) -> Vec<PickerRow> {
        let now = Clock::now(cx);
        self.review_entries(cx)
            .into_iter()
            .map(|entry| PickerRow {
                id: format!("proofread-review-choice/{}", entry.id),
                label: entry.words(now),
                selected: entry.on_screen,
                hint: None,
                choice: PickerChoice::Review(entry.id),
            })
            .collect()
    }

    /// The control in the title bar: the review the window has open, with how
    /// far the reviewer is, which returns to it, and the switcher that lists
    /// the others.
    pub(super) fn render_review_switcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let any = !self.review_entries(cx).is_empty();
        let named = self.named_review().map(|known| {
            let progress = known
                .covered
                .as_ref()
                .filter(|_| self.review.coverage.mode().is_shown())
                .map(|covered| format!(" · {} of {}", covered.reviewed, covered.files))
                .unwrap_or_default();
            format!("Review {}{progress}", known.short_name())
        });
        if named.is_none() && !any {
            return None;
        }
        let reviewing = self.reviewing(cx);
        let mut row = div()
            .id("proofread-review-switcher")
            .role(Role::Group)
            .test_support()
            .aria_label("Review switcher")
            .min_w_0()
            .flex()
            .items_center()
            .gap_1();
        if let Some(name) = named {
            row = row.child(
                Button::new("proofread-titlebar-review")
                    .small()
                    .ghost()
                    .min_w_0()
                    .label(name.clone())
                    .selected(reviewing)
                    .accessibility_label(name)
                    .tooltip(if reviewing {
                        "The review on screen"
                    } else {
                        "Return to this review, at the revisions it was pinned to"
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.return_to_named_review(window, cx);
                    })),
            );
        }
        Some(
            row.child(
                Button::new("proofread-review-switch")
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .icon(Icon::new(IconName::ChevronDown))
                    .accessibility_label("Switch review")
                    .tooltip("Reviews in progress on this device")
                    .disabled(!any)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_command("switch-review", window, cx);
                    })),
            )
            .into_any_element(),
        )
    }
}
