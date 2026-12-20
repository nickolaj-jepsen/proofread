use gpui_kit::component::Icon;
use proofread_review::ReviewKey;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::composer::WordsNotKept;
use super::*;
use crate::review_index;
use crate::review_state::{Facts, ReviewState, state_of};
use proofread_clock::Clock;
use proofread_review_index::{Covered, KnownReview, ReviewIndex};
use proofread_workspace_store::SavedSubject;

const NEEDS_YOU: &str = "Needs you";
const STARTED: &str = "Started";
const OTHER_BRANCHES: &str = "Other branches, by last change";
const START: &str = "Start a review";

const BRANCH_NEEDS_REPOSITORY: &str =
    "Reviewing a branch needs a repository. Open one here, then choose the branch again.";

const BRANCH_NEEDS_A_DEFAULT_BRANCH: &str = "Reviewing a branch compares it with the \
     repository's default branch, and this repository has none. Open the repository \
     whose branches you mean here.";

const SEEN_KEPT_SECONDS: i64 = 14 * 24 * 60 * 60;

#[derive(Default)]
pub(super) struct ReviewsState {
    index: Option<ReviewIndex>,
    items: Vec<KnownReview>,
    written: Option<KnownReview>,
    current: Option<ReviewKey>,
    failures: BTreeMap<ReviewKey, String>,
    generation: u64,
    unwritten: Vec<KnownReview>,
    write: Option<Task<()>>,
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

    pub(super) fn known(&self) -> &[KnownReview] {
        &self.items
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn fail(&mut self, key: ReviewKey, reason: String) {
        self.failures.insert(key, reason);
    }

    pub(super) fn reopened(&mut self, key: &ReviewKey) {
        self.failures.remove(key);
    }

    pub(super) fn are_written(&self) -> bool {
        self.unwritten.is_empty() && self.write.is_none()
    }

    fn remember(&mut self, known: KnownReview) {
        self.items.retain(|item| item.key() != known.key());
        self.items.push(known);
        review_index::order(&mut self.items);
        self.generation += 1;
    }
}

fn needs_you(count: usize) -> String {
    format!("{count} {} you", if count == 1 { "needs" } else { "need" })
}

pub(super) struct ReviewEntry {
    pub(super) key: ReviewKey,
    pub(super) known: KnownReview,
    pub(super) on_screen: bool,
    pub(super) failure: Option<String>,
    pub(super) state: Option<ReviewState>,
}

impl ReviewEntry {
    pub(super) fn detail(&self, now: i64) -> String {
        let age = proofread_clock::relative(now, self.known.touched);
        match &self.failure {
            Some(reason) => format!("could not be reopened: {reason} · {age}"),
            None => review_index::detail(&self.known, now).unwrap_or(age),
        }
    }

    pub(super) fn findings(&self) -> Option<String> {
        match self.known.unsent {
            0 => None,
            1 => Some("1 finding".to_owned()),
            count => Some(format!("{count} findings")),
        }
    }

    pub(super) fn pull_request_address(&self) -> Option<String> {
        match self.known.review.subject() {
            SavedSubject::PullRequest(pull) => Some(pull.address.clone()),
            SavedSubject::Branch(_) => None,
        }
    }
}

impl Proofread {
    pub(super) fn open_review_records(&mut self, store: &StateStore) {
        let generation = self.reviews.generation + 1;
        self.reviews = ReviewsState::beside(store);
        self.reviews.generation = generation;
    }

    pub(super) fn open_review_key(&self, cx: &App) -> Option<ReviewKey> {
        self.shown_scope(cx)
            .or_else(|| self.resume_scope())
            .map(|scope| scope.key)
    }

    pub(super) fn reviewing(&self, cx: &App) -> bool {
        self.open_review_key(cx).is_some()
    }

    pub(super) fn review_entries(&self, cx: &App) -> Vec<ReviewEntry> {
        let open = self.open_review_key(cx);
        let now = Clock::now(cx);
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
            tip_displayed_as(catalog.refs(), branch.feature.name())
                .is_some_and(|tip| tip.oid() != branch.feature.id())
        })
    }

    pub(super) fn named_review(&self) -> Option<&KnownReview> {
        let key = self.reviews.current.as_ref()?;
        self.reviews.items.iter().find(|known| &known.key() == key)
    }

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
        self.write_review_record(known.clone(), cx);
        self.reviews.written = Some(known.clone());
        self.reviews.remember(known);
        cx.notify();
    }

    /// One writer takes every record, so an older one never lands after a newer
    /// one, and what waits for it is only the newest of each review.
    fn write_review_record(&mut self, known: KnownReview, cx: &mut Context<Self>) {
        if self.reviews.index.is_none() {
            return;
        }
        let key = known.key();
        self.reviews
            .unwritten
            .retain(|waiting| waiting.key() != key);
        self.reviews.unwritten.push(known);
        self.write_waiting_records(cx);
    }

    fn write_waiting_records(&mut self, cx: &mut Context<Self>) {
        if self.reviews.write.is_some() || self.reviews.unwritten.is_empty() {
            return;
        }
        let Some(index) = self.reviews.index.clone() else {
            return;
        };
        let records = std::mem::take(&mut self.reviews.unwritten);
        self.reviews.write = Some(cx.spawn(async move |this, cx| {
            cx.background_spawn(async move {
                for known in &records {
                    // A record that cannot be written leaves the review unlisted
                    // after a restart; nothing in the session depends on it.
                    let _ = index.save(known);
                }
            })
            .await;
            this.update(cx, |this, cx| {
                this.reviews.write = None;
                this.write_waiting_records(cx);
                if this.reviews.are_written() {
                    this.complete_deferred_close(cx);
                }
            })
            .ok();
        }));
    }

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
        let mut touched = known.clone();
        touched.touched = Clock::now(cx);
        self.write_review_record(touched.clone(), cx);
        self.reviews.written = None;
        self.reviews.remember(touched);
        self.selected = None;
        self.observed_repository = None;
        let location = known_location(&known);
        self.attach_destination(Some((known, location.clone())), cx);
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

    pub(super) fn open_review(
        &mut self,
        known: KnownReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.replace_review(known, window, cx) {
            Ok(opened) => opened,
            Err(_) => {
                self.picker = None;
                self.focus_composer(window, cx);
                cx.notify();
                false
            }
        }
    }

    pub(super) fn end_review_surfaces_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.close_settings(window, cx);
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

    pub(super) fn back_to_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reviewing(cx) || self.local.read(cx).summary().is_none() {
            return;
        }
        let left_branch_review = self.review.branch.is_some();
        let left = if left_branch_review {
            self.close_branch_review(window, cx)
        } else {
            match self.change_source(ActiveSource::Local, window, cx) {
                Ok(()) => {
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
            self.attach_destination(None, cx);
        }
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn return_to_named_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reviewing(cx) {
            self.detail_focus.focus(window, cx);
            return;
        }
        if let Some(known) = self.named_review().cloned() {
            self.open_review(known, window, cx);
        }
    }

    /// A commit belongs to a review when it is one of the commits the review's
    /// feature adds to its target: reachable from the pinned feature tip, and
    /// not from the pinned target tip, among the commits the history holds.
    pub(super) fn review_of_commit(&self, oid: &str, cx: &App) -> Option<ReviewEntry> {
        let mut reviews = self.review_entries(cx);
        reviews.retain(|entry| !entry.on_screen);
        if reviews.is_empty() {
            return None;
        }
        let parents: HashMap<&str, &[String]> = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .map(|entry| (entry.oid(), entry.parents()))
            .collect();
        reviews.into_iter().find(|entry| {
            let (base, head) = match entry.known.review.subject() {
                SavedSubject::Branch(branch) => (branch.target.id(), branch.feature.id()),
                SavedSubject::PullRequest(pull) => (pull.base.as_str(), pull.head.as_str()),
            };
            reaches(&parents, head, oid) && !reaches(&parents, base, oid)
        })
    }

    pub(super) fn continuing_review(&self, cx: &App) -> Option<ReviewEntry> {
        let Some(SelectedEntry::Local(description)) = self.selected_entry(cx) else {
            return None;
        };
        self.review_of_commit(description.metadata().id(), cx)
    }

    pub(super) fn continue_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.continuing_review(cx) {
            self.open_review(entry.known, window, cx);
        }
    }

    fn new_commits_of(&self, known: &KnownReview, cx: &App) -> Option<String> {
        let SavedSubject::Branch(saved) = known.review.subject() else {
            return None;
        };
        let local = self.local.read(cx);
        if local.summary()?.id().as_str() != saved.repository {
            return None;
        }
        let tip = tip_displayed_as(local.catalog()?.refs(), saved.feature.name())?;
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

    pub(super) fn review_rows(&self, cx: &App) -> Vec<PickerRow> {
        let now = Clock::now(cx);
        let entries = self.review_entries(cx);
        let badge = |state: ReviewState| Badge {
            words: state.words().to_owned(),
            loud: state.asks_for_you(),
        };
        let entry_badge = |entry: &ReviewEntry| -> Option<Badge> {
            if entry.failure.is_some() {
                return None;
            }
            let state = entry.state.map(badge);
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
            self.waiting_reviews(&entries, cx)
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

    pub(super) fn review_branch(
        &mut self,
        feature: proofread_git::RefTip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match self.branch_review_target(cx) {
            Ok(target) => target,
            Err(reason) => {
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
            self.focus_composer(window, cx);
            cx.notify();
            return;
        }
        self.show_branch(Self::branch_request(&target, &feature), cx);
    }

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

    pub(super) fn enter_repository_for_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        self.change_source(ActiveSource::Local, window, cx)?;
        self.select_first_local(cx);
        Ok(())
    }

    pub(super) fn render_review_switcher(&self, cx: &mut Context<Self>) -> AnyElement {
        let named = self.named_review().map(review_index::short_name);
        let entries = self.review_entries(cx);
        let waiting = self.waiting_reviews(&entries, cx).len();
        let asking = entries
            .iter()
            .filter(|entry| entry.state.is_some_and(ReviewState::asks_for_you))
            .count();
        let updated = self.updated_total(cx);
        let status = if waiting == 0 && updated > 0 {
            Some(format!("{updated} updated"))
        } else if asking + waiting > 0 {
            Some(needs_you(asking + waiting))
        } else {
            None
        };
        let picker_is_reviews = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.kind == PickerKind::Reviews);
        let choose = Button::new("proofread-review-switch")
            .ghost()
            .selected(picker_is_reviews)
            .tooltip_with_action(
                "Switch review",
                &crate::SwitchReview,
                Some(WORKSPACE_KEY_CONTEXT),
            )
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
            .min_w(rems(2.))
            .max_w(rems(20.))
            .label(name.clone())
            .accessibility_label(format!("Review {name}"))
            .selected(reviewing)
            .tooltip(if reviewing {
                format!("{name}\nSwitch review")
            } else {
                format!("{name}\nReturn to this review, at the revisions it was pinned to")
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if reviewing {
                    this.run_command("switch-review", window, cx);
                } else {
                    this.return_to_named_review(window, cx);
                }
            }));
        place_control("proofread-review-switcher", "Review", go, choose, 2., cx)
    }
}

/// The first of `refs` shown as `name`. What a ref is shown as ends its full
/// name, so only the few that end so are put into words.
fn tip_displayed_as<'a>(
    refs: &'a [proofread_git::RefTip],
    name: &str,
) -> Option<&'a proofread_git::RefTip> {
    refs.iter()
        .find(|tip| tip.name().ends_with(name) && tip.display() == name)
}

/// Whether `oid` is `from` or one of its ancestors, among the commits held. A
/// commit that is not held still reaches itself.
fn reaches<'a>(parents: &HashMap<&'a str, &'a [String]>, from: &'a str, oid: &str) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![from];
    while let Some(next) = pending.pop() {
        if next == oid {
            return true;
        }
        if seen.insert(next)
            && let Some(parents) = parents.get(next)
        {
            pending.extend(parents.iter().map(String::as_str));
        }
    }
    false
}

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

/// A record whose host and repository disagree has none, so its path is never
/// opened on the wrong machine.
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
    use super::{needs_you, reaches, review_choice_id};
    use proofread_review_id::{ReviewId, ReviewKey, ReviewSourceId, branch_draft_key};
    use std::collections::{BTreeSet, HashMap};

    #[test]
    fn the_count_of_reviews_that_need_you_agrees_in_number() {
        assert_eq!(needs_you(1), "1 needs you");
        assert_eq!(needs_you(2), "2 need you");
    }

    #[test]
    fn a_commit_is_reached_when_it_is_among_all_the_commits_reachable() {
        let reachable = |history: &HashMap<&str, &[String]>, from: &str| {
            let mut seen = BTreeSet::new();
            let mut pending = vec![from.to_owned()];
            while let Some(next) = pending.pop() {
                if seen.insert(next.clone())
                    && let Some(parents) = history.get(next.as_str())
                {
                    pending.extend(parents.iter().cloned());
                }
            }
            seen
        };
        let mut seed = 3_u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let name = |commit: usize| format!("c{commit}");
        for _ in 0..60 {
            // Newest first, each with up to three older parents; some name
            // commits older than the twelve that are held.
            let commits: Vec<(String, Vec<String>)> = (0..12)
                .map(|commit| {
                    let parents = (0..next(4)).map(|_| name(commit + 1 + next(4))).collect();
                    (name(commit), parents)
                })
                .collect();
            let history: HashMap<&str, &[String]> = commits
                .iter()
                .map(|(oid, parents)| (oid.as_str(), parents.as_slice()))
                .collect();
            let names: Vec<String> = (0..17).map(name).collect();
            for from in &names {
                let all = reachable(&history, from);
                for oid in &names {
                    assert_eq!(
                        reaches(&history, from, oid),
                        all.contains(oid),
                        "{oid} from {from} in {commits:?}"
                    );
                }
            }
        }
    }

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
