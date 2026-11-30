//! Private findings in the workspace: which draft is open, how a finding is
//! worded for a reader, and the cards that show one.
//!
//! The draft belongs to one reviewer and one review, and it stays on this
//! device. Nothing here makes a request, submits anything, or marks a file
//! read: writing a finding is not a verdict and not coverage. The words the
//! interface uses say so where the reviewer writes and reads — a finding is
//! "private" and "not sent", and it is never called an issue or a bug, because
//! a finding may be a question, a note, or praise as well as a defect.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use proofread_review::{
    Carried, CarriedPlace, CarryReport, Comparison, ComparisonContext, ComposerPlace, Delivered,
    Delivery, Destination, DraftError, FileId, Finding, FindingId, FindingOrigin, FindingTarget,
    Inclusion, ReviewDraft, ReviewId, ReviewKey, ReviewSourceId, RunEffect, RunRecord, Shown, Side,
};
use proofread_review::{MAX_RUN_EFFECTS, MAX_RUN_REVISIONS, MAX_RUN_TEXT, MAX_UNDO_LINES};

use crate::drafts::DraftStore;
use crate::publications::{Journal, Ledger, Standing};

/// What every private finding says first; what became of it follows.
pub(crate) const PRIVATE_BASE: &str = "Private finding · on this device only";

/// What the history says about one finding, ready to draw: where it stands in a
/// phrase, and a line for each time it was sent, each attempt that is not
/// confirmed, and an edit made since.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) phrase: String,
    pub(crate) notes: Vec<String>,
    /// Whether a copy of the finding was sent, or may have been: the original
    /// stays private on this device either way, and is called the original
    /// wherever a copy is also spoken of.
    pub(crate) has_copy: bool,
}

/// The marks of every finding of the open draft.
pub(crate) type Marks = Rc<std::collections::BTreeMap<FindingId, Mark>>;

/// Which plugin run is contributing findings, and when.
pub(crate) struct Contributor {
    pub(crate) plugin: String,
    pub(crate) title: String,
    pub(crate) run: u64,
    pub(crate) at: u64,
}

/// What a plugin's findings became in the draft.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Contributed {
    /// Findings written to the draft.
    pub(crate) added: usize,
    /// Findings the plugin contributed before, whose words and place it changed
    /// because the reviewer had not touched them.
    pub(crate) updated: usize,
    /// Findings the plugin withdrew, which the reviewer had not touched.
    pub(crate) withdrawn: usize,
    /// Findings the plugin had already contributed here and offered again
    /// unchanged, left as they are.
    pub(crate) kept: usize,
    /// Findings whose update or withdrawal was not applied because the reviewer
    /// had changed, removed or sent them.
    pub(crate) left: usize,
    /// Findings not written because the draft holds as many as it can.
    pub(crate) full: usize,
    /// Findings the draft refused for another reason.
    pub(crate) refused: usize,
    /// Items refused by the application (a withdrawal of a key the plugin never
    /// contributed, too many revisions in one run), with the first reasons.
    pub(crate) refused_items: Vec<String>,
    /// What was done, one by one, within [`MAX_RUN_EFFECTS`].
    pub(crate) effects: Vec<RunEffect>,
    /// How many effects past the bound were not itemized.
    pub(crate) omitted: usize,
}

impl Contributed {
    /// Itemize an effect, or count it when the record is full.
    ///
    /// An update or a withdrawal is always itemized (a run makes at most
    /// [`MAX_RUN_REVISIONS`]): it carries what the finding was, which an undo
    /// cannot do without.
    pub(crate) fn note(&mut self, effect: RunEffect) {
        let revision = matches!(
            effect,
            RunEffect::Updated { .. } | RunEffect::Withdrew { .. }
        );
        if revision || self.effects.len() < MAX_RUN_EFFECTS {
            self.effects.push(effect);
        } else {
            self.omitted += 1;
        }
    }

    fn refuse(&mut self, why: String) {
        self.refused_items.push(why);
    }
}

/// How an undo is to be recorded on the run, once its finding steps are done.
pub(crate) struct Finish {
    pub(crate) number: u64,
    pub(crate) at: u64,
    /// What the undo already did elsewhere (coverage), to be recorded with it.
    pub(crate) done_before: Vec<String>,
    pub(crate) kept: Vec<String>,
    /// What could not be done elsewhere. A run with any of it is not recorded
    /// as undone, so it can be undone again.
    pub(crate) not_done: Vec<String>,
}

/// What the finding steps of an undo did.
#[derive(Debug, Default)]
pub(crate) struct UndoApplied {
    pub(crate) done: Vec<String>,
    pub(crate) failed: Vec<String>,
    /// The run was recorded as undone.
    pub(crate) finished: bool,
}

/// A step's line, said as done.
pub(crate) fn past(line: &str) -> String {
    let (first, rest) = line.split_once(' ').unwrap_or((line, ""));
    let first = match first {
        "remove" => "removed",
        "put" => "put",
        other => other,
    };
    let mut text = format!("{first} {rest}");
    if let Some(letter) = text.get(..1) {
        text = format!("{}{}", letter.to_uppercase(), &text[1..]);
    }
    text
}

fn bounded_lines(mut lines: Vec<String>) -> Vec<String> {
    let extra = lines.len().saturating_sub(MAX_UNDO_LINES);
    lines.truncate(MAX_UNDO_LINES);
    for line in &mut lines {
        *line = clip(line);
    }
    if extra > 0 {
        lines.push(format!("and {extra} more"));
    }
    lines
}

/// What the reviewer has done to a finding since a plugin contributed it. Any
/// of it makes the finding theirs to keep: a run does not overwrite it, and an
/// undo does not take it away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Touched {
    /// The reviewer changed its words.
    pub(crate) edited: bool,
    /// A confirmed publication carries it.
    pub(crate) sent: bool,
    /// An attempt that may have carried it is not confirmed.
    pub(crate) unconfirmed: bool,
}

impl Touched {
    pub(crate) fn any(self) -> bool {
        self.edited || self.sent || self.unconfirmed
    }
}

fn clip(text: &str) -> String {
    let mut clipped: String = text.chars().take(MAX_RUN_TEXT).collect();
    if text.chars().count() > MAX_RUN_TEXT {
        clipped.push('\u{2026}');
    }
    clipped
}

/// The review a draft belongs to, and the revisions it was pinned to.
///
/// It is derived from what the workspace shows and is the draft's key: a
/// different review is a different draft, and a review that moves to newer
/// revisions keeps its draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewScope {
    pub(crate) key: ReviewKey,
    pub(crate) base_revision: String,
    pub(crate) head_revision: String,
}

impl ReviewScope {
    pub(crate) fn same_review(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

/// The draft a local branch comparison keeps: the repository's own source, and
/// a review named by the two branch names the reviewer chose.
///
/// The revisions are not part of the key: a review that moves to newer
/// revisions keeps its draft. Two repositories with the same branch names have
/// different sources, and two comparisons in one repository have different
/// reviews.
pub(crate) fn branch_draft_key(repository: &str, base_name: &str, head_name: &str) -> ReviewKey {
    ReviewKey::new(
        ReviewSourceId::new(format!("git/{repository}")),
        ReviewId::new(format!("git/branch/{base_name}..{head_name}")),
    )
}

/// The draft the workspace has open, and what the reviewer last learned about
/// keeping it.
#[derive(Default)]
pub(crate) struct Findings {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    draft: Option<ReviewDraft>,
    panel_open: bool,
    notice: Option<String>,
    /// What this device sent from the open review, apart from the originals.
    ledger: Ledger,
    /// The words of findings an update took out of the forge selection because
    /// their line was not found in the new review, until the reviewer has seen
    /// or changed the selection.
    released_by_update: Vec<String>,
    /// Whether words kept for a composer changed in memory since the draft was
    /// last written to this device.
    unsaved_changed: bool,
}

impl Findings {
    pub(crate) fn with_store(store: Option<DraftStore>, journal: Journal) -> Self {
        Self {
            store,
            ledger: Ledger::new(journal),
            ..Self::default()
        }
    }

    /// Where this device keeps the drafts, when it keeps any.
    pub(crate) fn store(&self) -> Option<DraftStore> {
        self.store.clone()
    }

    /// What an update took out of the forge selection, in the findings' own
    /// words, until the reviewer has seen or changed the selection.
    pub(crate) fn released_by_update(&self) -> &[String] {
        &self.released_by_update
    }

    /// The reviewer has seen what the update took out of the selection.
    pub(crate) fn acknowledge_released(&mut self) {
        self.released_by_update.clear();
    }

    /// What was sent from the open review.
    pub(crate) fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub(crate) fn ledger_mut(&mut self) -> &mut Ledger {
        &mut self.ledger
    }

    /// The marks of the open draft's findings, from what the history says.
    pub(crate) fn marks(&self) -> Marks {
        let marks = self
            .draft
            .iter()
            .flat_map(|draft| draft.findings())
            .map(|finding| {
                let standing = self.ledger.standing(finding.id());
                let mut notes = standing.notes(finding.text());
                let waiting = ComposerPlace::Finding(finding.id().clone());
                if self.unsaved(&waiting).is_some() {
                    notes.push(
                        "New words for this finding are waiting: Edit offers them.".to_owned(),
                    );
                }
                (
                    finding.id().clone(),
                    Mark {
                        phrase: standing.phrase(),
                        notes,
                        has_copy: standing.was_sent() || !standing.uncertain.is_empty(),
                    },
                )
            })
            .collect();
        Rc::new(marks)
    }

    /// How one finding stands: private, sent, edited since, or not confirmed.
    pub(crate) fn standing(&self, id: &FindingId) -> Standing {
        self.ledger.standing(id)
    }

    /// Open the draft of the review `scope` names, or close the draft when no
    /// review is shown. Returns whether the open draft changed.
    pub(crate) fn follow(&mut self, scope: Option<ReviewScope>) -> bool {
        let same = match (&self.scope, &scope) {
            (Some(open), Some(wanted)) => open.same_review(wanted),
            (None, None) => true,
            _ => false,
        };
        if same {
            // The review moved to other revisions: the draft is the same one.
            self.scope = scope;
            return false;
        }
        // What was typed and not yet written down belongs to the draft being left.
        self.flush_unsaved();
        self.notice = None;
        self.released_by_update.clear();
        self.draft = scope.as_ref().map(|scope| match &self.store {
            Some(store) => store.load(&scope.key),
            None => ReviewDraft::new(scope.key.source().clone(), scope.key.review().clone()),
        });
        self.ledger
            .follow(scope.as_ref().map(|scope| scope.key.clone()));
        self.scope = scope;
        true
    }

    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    pub(crate) fn draft(&self) -> Option<&ReviewDraft> {
        self.draft.as_ref()
    }

    pub(crate) fn panel_open(&self) -> bool {
        self.panel_open
    }

    pub(crate) fn toggle_panel(&mut self) {
        self.panel_open = !self.panel_open;
    }

    /// Show the panel, whatever it was.
    pub(crate) fn show_panel(&mut self) {
        self.panel_open = true;
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn say(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    pub(crate) fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// Write a new finding and keep the draft.
    #[cfg(test)]
    pub(crate) fn add(
        &mut self,
        text: &str,
        against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<FindingId, DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        let id = draft.add(text, against, target)?;
        self.keep();
        Ok(id)
    }

    /// Replace a finding's words and keep the draft.
    #[cfg(test)]
    pub(crate) fn edit(&mut self, id: &FindingId, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.edit(id, text)?;
        self.keep();
        Ok(())
    }

    /// Remove a finding and keep the draft.
    pub(crate) fn remove(&mut self, id: &FindingId) -> Option<Finding> {
        let removed = self.draft.as_mut()?.remove(id)?;
        self.keep();
        Some(removed)
    }

    /// Save new words as a finding, and with them forget the words kept for the
    /// composer's `place`. One write keeps both.
    pub(crate) fn save_new(
        &mut self,
        place: &ComposerPlace,
        text: &str,
        against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<FindingId, DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        let id = draft.add(text, against, target)?;
        draft.discard_unsaved(place);
        self.unsaved_changed = false;
        self.keep();
        Ok(id)
    }

    /// Replace a finding's words, and forget the words kept for the composer's
    /// `place`, in one write.
    pub(crate) fn save_edit(
        &mut self,
        place: &ComposerPlace,
        id: &FindingId,
        text: &str,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.edit(id, text)?;
        draft.discard_unsaved(place);
        self.unsaved_changed = false;
        self.keep();
        Ok(())
    }

    /// The words kept for `place`, which are not a finding.
    pub(crate) fn unsaved(&self, place: &ComposerPlace) -> Option<&str> {
        self.draft.as_ref()?.unsaved(place)
    }

    /// Every place that holds words that are not a finding.
    pub(crate) fn unsaved_places(&self) -> Vec<ComposerPlace> {
        self.draft
            .iter()
            .flat_map(|draft| draft.unsaved_places())
            .map(|(place, _)| place.clone())
            .collect()
    }

    /// Hold the words typed at `place` in memory. They reach this device when the
    /// composer closes, when the window does, and when something else writes the
    /// draft: a write for every keystroke would be a write for every letter.
    pub(crate) fn hold_unsaved(
        &mut self,
        place: ComposerPlace,
        text: &str,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.keep_unsaved(place, text)?;
        self.unsaved_changed = true;
        Ok(())
    }

    /// Forget the words kept for `place` in memory: they moved to another place,
    /// and the write that keeps them there takes this away too.
    pub(crate) fn forget_unsaved(&mut self, place: &ComposerPlace) {
        if let Some(draft) = self.draft.as_mut() {
            draft.discard_unsaved(place);
            self.unsaved_changed = true;
        }
    }

    /// Throw away the words kept for `place`, and write the draft.
    pub(crate) fn discard_unsaved(&mut self, place: &ComposerPlace) {
        if let Some(draft) = self.draft.as_mut() {
            draft.discard_unsaved(place);
            self.unsaved_changed = false;
            self.keep();
        }
    }

    /// Write the draft to this device if words kept in memory have not reached it.
    pub(crate) fn flush_unsaved(&mut self) {
        if std::mem::take(&mut self.unsaved_changed) {
            self.keep();
        }
    }

    /// What the forge already has, or may: the findings out of its selection by
    /// default, from what the history says.
    pub(crate) fn held(&self) -> Delivered {
        let mut held = Delivered::none();
        for finding in self.draft.iter().flat_map(|draft| draft.findings()) {
            let standing = self.ledger.standing(finding.id());
            if standing.was_sent() {
                held.hold(finding.id().clone(), Delivery::Sent);
            }
            if !standing.uncertain.is_empty() {
                held.hold(finding.id().clone(), Delivery::NotConfirmed);
            }
        }
        held
    }

    /// Where a finding stands in `destination`'s selection.
    pub(crate) fn inclusion(&self, destination: Destination, id: &FindingId) -> Option<Inclusion> {
        self.draft
            .as_ref()?
            .inclusion(destination, id, &self.held())
    }

    /// The findings in `destination`'s selection, in the order they were
    /// written.
    pub(crate) fn selected(&self, destination: Destination) -> Vec<&Finding> {
        self.draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft.selected(destination, &self.held()))
    }

    /// Leave a finding out of `destination`'s selection, and keep the draft.
    /// Neither the other destination's selection nor the finding changes.
    pub(crate) fn leave_out(
        &mut self,
        destination: Destination,
        id: &FindingId,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.leave_out(destination, id)?;
        self.released_by_update.clear();
        self.keep();
        Ok(())
    }

    /// Put a finding back into `destination`'s selection, and keep the draft.
    /// A finding the forge already has is put in to be sent again.
    pub(crate) fn put_in(
        &mut self,
        destination: Destination,
        id: &FindingId,
    ) -> Result<(), DraftError> {
        let held = self.held();
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.put_in(destination, id, &held)?;
        self.released_by_update.clear();
        self.keep();
        Ok(())
    }

    /// Keep the outcome the reviewer asks of a handoff, and keep the draft.
    pub(crate) fn set_outcome(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Handoff, text)?;
        self.keep();
        Ok(())
    }

    /// The findings were carried by a submission: any choice to send them
    /// again is spent, so a second submission does not include them by default.
    /// The findings themselves are not changed.
    pub(crate) fn settle_send_again(&mut self, ids: &[FindingId]) {
        if let Some(draft) = self.draft.as_mut() {
            draft.settle_send_again(ids);
        }
    }

    /// Keep the summary being written for the forge, and keep the draft.
    pub(crate) fn set_summary(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Forge, text)?;
        self.keep();
        Ok(())
    }

    /// The number of the next plugin run of the open review, kept so it is never
    /// handed out twice.
    pub(crate) fn take_run_number(&mut self) -> Option<u64> {
        let number = self.draft.as_mut()?.take_run_number();
        self.keep();
        Some(number)
    }

    /// The publication standing of every finding of the open draft.
    pub(crate) fn standings(&self) -> std::collections::BTreeMap<FindingId, Standing> {
        self.draft
            .iter()
            .flat_map(|draft| draft.findings())
            .map(|finding| (finding.id().clone(), self.ledger.standing(finding.id())))
            .collect()
    }

    /// Carry out the finding steps of an undo, and, when nothing failed and the
    /// run is to be recorded as undone, that too, in one write of the draft.
    ///
    /// A draft that cannot be written is put back exactly as it was, so the
    /// reviewer is told nothing was undone rather than shown a draft that is
    /// different from the file. Publication records are not read or written.
    pub(crate) fn undo_steps(
        &mut self,
        steps: &[(crate::runs::Step, String)],
        finish: Option<Finish>,
    ) -> UndoApplied {
        use crate::runs::Step;
        let mut applied = UndoApplied::default();
        let Some(draft) = self.draft.as_mut() else {
            applied
                .failed
                .push("no draft is open for this review".to_owned());
            return applied;
        };
        let backup = draft.clone();
        for (step, line) in steps {
            let outcome = match step {
                Step::RemoveFinding(id) => match draft.remove(id) {
                    Some(removed) => {
                        if let Some(origin) = removed.origin() {
                            draft.forget_contribution(origin.plugin(), origin.key());
                        }
                        Ok(())
                    }
                    None => Err("it is no longer in the draft"),
                },
                Step::RestoreRevised(before) => draft
                    .put_back_revised((**before).clone())
                    .map_err(|_| "it is no longer in the draft"),
                Step::PutBack(before) => draft.put_back((**before).clone()).map_err(|why| {
                    if why == DraftError::Full {
                        "the draft holds as many findings as it can"
                    } else {
                        "a finding with that identity is already there"
                    }
                }),
                Step::RemoveMark(_) => continue,
            };
            match outcome {
                Ok(()) => applied.done.push(past(line)),
                Err(why) => applied.failed.push(format!("{line}: {why}")),
            }
        }
        if let Some(finish) = finish
            && applied.failed.is_empty()
            && finish.not_done.is_empty()
        {
            let mut done = finish.done_before;
            done.extend(applied.done.iter().cloned());
            applied.finished = draft.mark_run_undone(
                finish.number,
                proofread_review::RunUndone {
                    at: finish.at,
                    done: bounded_lines(done),
                    kept: bounded_lines(finish.kept),
                    not_done: Vec::new(),
                },
            );
        }
        if applied.done.is_empty() && !applied.finished {
            return applied;
        }
        if let Some(store) = &self.store
            && store
                .save(self.draft.as_ref().expect("the draft is open"))
                .is_err()
        {
            self.draft = Some(backup);
            applied.failed.append(&mut applied.done);
            applied.failed.push(
                "the draft could not be saved on this device, so it was left as it was".to_owned(),
            );
            applied.finished = false;
        }
        applied
    }

    /// What the reviewer has done to `finding` since it arrived.
    pub(crate) fn touched(&self, finding: &Finding) -> Touched {
        let standing = self.ledger.standing(finding.id());
        Touched {
            edited: finding.edited_by_reviewer(),
            sent: standing.was_sent(),
            unconfirmed: !standing.uncertain.is_empty(),
        }
    }

    /// Apply what a plugin's run offered, each finding attributed to it and
    /// in the selection like any other, and keep the draft once.
    ///
    /// A key the plugin already contributed here is the same observation: if it
    /// says something else now and the reviewer has not touched the finding, its
    /// words and place are replaced; if the reviewer has, nothing changes and
    /// the run records what it says now. A withdrawal removes an untouched
    /// finding and keeps a touched one. A key the reviewer removed stays
    /// removed. Nothing the plugin did not contribute is ever reached, and a
    /// finding missing from the result is never withdrawn by absence.
    pub(crate) fn contribute(
        &mut self,
        items: &[proofread_extensions::ContributedFinding],
        withdrawals: &[String],
        against: &ComparisonContext,
        who: &Contributor,
    ) -> Contributed {
        let mut tally = Contributed::default();
        if self.draft.is_none() {
            return tally;
        }
        let mut changed = false;
        let mut revisions = 0;
        for item in items {
            let existing = self
                .draft
                .as_ref()
                .and_then(|draft| draft.contributed_finding(&who.plugin, &item.key))
                .cloned();
            let origin = FindingOrigin::new(
                who.plugin.clone(),
                who.title.clone(),
                who.run,
                item.key.clone(),
                who.at,
            );
            if let Some(existing) = existing {
                if existing.text() == item.text && existing.target() == &item.target {
                    tally.kept += 1;
                    continue;
                }
                let words = clip(&item.text);
                if self.touched(&existing).any() {
                    tally.left += 1;
                    tally.note(RunEffect::Disagreed {
                        id: existing.id().clone(),
                        key: item.key.clone(),
                        text: words,
                        place: target_place(&item.target),
                    });
                    continue;
                }
                if revisions >= MAX_RUN_REVISIONS {
                    tally.refuse(format!(
                        "update of {:?}: one run may update or withdraw at most \
                         {MAX_RUN_REVISIONS} findings, so it could not be undone",
                        item.key
                    ));
                    continue;
                }
                let Some(draft) = self.draft.as_mut() else {
                    continue;
                };
                let place = target_place(&item.target);
                match draft.revise_contributed(
                    existing.id(),
                    item.text.clone(),
                    against.clone(),
                    item.target.clone(),
                    origin,
                ) {
                    Ok(()) => {
                        revisions += 1;
                        tally.updated += 1;
                        changed = true;
                        tally.note(RunEffect::Updated {
                            before: Box::new(existing),
                            text: words,
                            place,
                        });
                    }
                    Err(_) => tally.refused += 1,
                }
                continue;
            }
            let Some(draft) = self.draft.as_mut() else {
                continue;
            };
            if draft.has_contribution(&who.plugin, &item.key) {
                // The reviewer removed it: it stays removed.
                tally.left += 1;
                continue;
            }
            match draft.add_contributed(
                item.text.clone(),
                against.clone(),
                item.target.clone(),
                origin,
            ) {
                Ok(id) => {
                    tally.added += 1;
                    changed = true;
                    tally.note(RunEffect::Added {
                        id,
                        key: item.key.clone(),
                        text: clip(&item.text),
                        place: target_place(&item.target),
                    });
                }
                Err(DraftError::Full) => tally.full += 1,
                Err(_) => tally.refused += 1,
            }
        }
        for key in withdrawals {
            let existing = self
                .draft
                .as_ref()
                .and_then(|draft| draft.contributed_finding(&who.plugin, key))
                .cloned();
            let Some(existing) = existing else {
                let known = self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.has_contribution(&who.plugin, key));
                if known {
                    // Already gone: the reviewer removed it.
                    tally.left += 1;
                } else {
                    let why = self
                        .draft
                        .as_ref()
                        .map(|draft| absent_key(draft, &who.plugin, key));
                    tally.refuse(format!(
                        "withdrawal of {key:?}: {}",
                        why.unwrap_or_else(|| "no draft is open".to_owned())
                    ));
                }
                continue;
            };
            if self.touched(&existing).any() {
                tally.left += 1;
                tally.note(RunEffect::WithdrawalKept {
                    id: existing.id().clone(),
                    key: key.clone(),
                });
                continue;
            }
            if revisions >= MAX_RUN_REVISIONS {
                tally.refuse(format!(
                    "withdrawal of {key:?}: one run may update or withdraw at most \
                     {MAX_RUN_REVISIONS} findings, so it could not be undone"
                ));
                continue;
            }
            let removed = self
                .draft
                .as_mut()
                .and_then(|draft| draft.withdraw_contributed(existing.id()));
            if let Some(before) = removed {
                revisions += 1;
                tally.withdrawn += 1;
                changed = true;
                tally.note(RunEffect::Withdrew {
                    before: Box::new(before),
                });
            }
        }
        if changed {
            self.keep();
        }
        tally
    }

    /// Keep what a run did in the draft of the review `scope` names, which need
    /// not be the one open: a run that ended after the reviewer moved on is
    /// still recorded in the review it ran for.
    pub(crate) fn record_run_in(&mut self, scope: &ReviewScope, record: RunRecord) {
        let open = self
            .scope
            .as_ref()
            .is_some_and(|open| open.same_review(scope));
        if open && let Some(draft) = self.draft.as_mut() {
            draft.record_run(record);
            self.keep();
            return;
        }
        if let Some(store) = &self.store {
            let mut draft = store.load(&scope.key);
            draft.record_run(record);
            let _ = store.save(&draft);
        }
    }

    /// Carry every finding to the comparison an update moved the review to, and
    /// keep the draft. No finding is removed or reworded.
    pub(crate) fn carry_forward(
        &mut self,
        comparison: &Comparison,
        against: &ComparisonContext,
        forge: bool,
    ) -> Option<CarryReport> {
        let held = self.held();
        let draft = self.draft.as_mut()?;
        let before: Vec<FindingId> = draft
            .selected(Destination::Forge, &held)
            .iter()
            .map(|finding| finding.id().clone())
            .collect();
        let report = draft.carry_forward(comparison, against);
        // A review with no forge has no GitHub selection to drop out of.
        self.released_by_update = before
            .iter()
            .filter(|_| forge)
            .filter(|id| !draft.is_selected(Destination::Forge, id, &held))
            .filter_map(|id| draft.finding(id))
            .map(|finding| finding.text().to_owned())
            .collect();
        self.keep();
        Some(report)
    }

    /// Keep an unmatched finding as it is, and keep the draft.
    pub(crate) fn keep_unmatched(&mut self, id: &FindingId) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.keep_unmatched(id)?;
        self.keep();
        Ok(())
    }

    /// Place an unmatched finding on a line the reviewer chose, and keep the
    /// draft.
    pub(crate) fn place_on_line(
        &mut self,
        id: &FindingId,
        comparison: &Comparison,
        against: &ComparisonContext,
        file: &FileId,
        side: Side,
        line: usize,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.place_on_line(id, comparison, against, file, side, line)?;
        self.keep();
        Ok(())
    }

    /// Save the draft to this device.
    ///
    /// A save that fails is said out loud, because the reviewer would
    /// otherwise believe their words were safe; the draft stays in memory and
    /// the next change tries again. The write is small and atomic, so it is
    /// done before the change is reported: an interrupted session never loses
    /// a finding the reviewer saw saved.
    fn keep(&mut self) {
        let (Some(store), Some(draft)) = (&self.store, &self.draft) else {
            return;
        };
        self.notice = store.save(draft).err().map(|_| {
            "This draft could not be saved on this device. It is kept for this session.".to_owned()
        });
    }
}

/// Where a target is, in words, as a run's record keeps it.
fn target_place(target: &FindingTarget) -> String {
    match target {
        FindingTarget::Comparison => "the whole comparison".to_owned(),
        FindingTarget::File(file) => format!("file {}", file.path()),
        FindingTarget::Line(file, line) => format!(
            "line {} of {} ({} side)",
            line.line(),
            file.path(),
            side_word(line.side())
        ),
        _ => "an unknown place".to_owned(),
    }
}

/// Where a finding is, in words: the same phrase the card, the draft list and
/// the composer use. After an update it says where the finding is in the review
/// now, or what it was written on when that place could not be found.
pub(crate) fn place(finding: &Finding) -> String {
    match finding.shown() {
        Shown::Comparison => "the whole comparison".to_owned(),
        Shown::File(file) => format!("file {}", file.path()),
        Shown::Line(file, line) => {
            let mut text = format!(
                "line {} of {} ({} side)",
                line.line(),
                file.path(),
                side_word(line.side())
            );
            if let Some(CarriedPlace::Line {
                moved_from: Some(from),
                ..
            }) = finding.carried().map(Carried::place)
            {
                text.push_str(&format!(", moved from line {from}"));
            }
            text
        }
        Shown::Unmatched(_) => match finding.target() {
            FindingTarget::Line(file, line) => format!(
                "line {} of {} ({} side), not found in the updated review",
                line.line(),
                file.path(),
                side_word(line.side())
            ),
            FindingTarget::File(file) => {
                format!("file {}, no longer in this review", file.path())
            }
            _ => "an unknown place".to_owned(),
        },
    }
}

/// What an update did to a finding, in plain words, when it did anything a
/// reader must know: where the line went, or why it could not be found, with
/// what the line said when it was written.
pub(crate) fn update_note(finding: &Finding) -> Option<String> {
    let reason = finding.unmatched_reason()?;
    let mut text = reason.explanation().to_owned();
    if let FindingTarget::Line(_, line) = finding.target() {
        text.push_str(&format!(" It said: {}", line.text()));
    }
    if finding.is_kept_unmatched() {
        text.push_str(" You kept it as it is.");
    }
    Some(text)
}

/// The revisions a finding was written on, when they are not the ones the
/// review stands on now.
pub(crate) fn written_on_note(finding: &Finding) -> Option<String> {
    let carried = finding.carried()?;
    let was = finding.written_against();
    let now = carried.against();
    if was.base_revision() == now.base_revision() && was.head_revision() == now.head_revision() {
        return None;
    }
    let short = |revision: &str| revision.chars().take(7).collect::<String>();
    Some(format!(
        "Written on {} → {}, the review is now at {} → {}",
        short(was.base_revision()),
        short(was.head_revision()),
        short(now.base_revision()),
        short(now.head_revision())
    ))
}

/// What a finding was written against, in words: the pinned revisions, and for
/// a line the text it said then. It is what a later update compares with.
pub(crate) fn written_against(finding: &Finding) -> String {
    let against = finding.written_against();
    let short = |revision: &str| revision.chars().take(7).collect::<String>();
    let mut text = format!(
        "Written against {} → {}",
        short(against.base_revision()),
        short(against.head_revision())
    );
    if let FindingTarget::Line(_, line) = finding.target() {
        text.push_str(&format!(" · the line said: {}", line.text()));
    }
    text
}

/// A side's name for a reader.
pub(crate) fn side_word(side: Side) -> &'static str {
    match side {
        Side::Original => "original",
        Side::Modified => "modified",
    }
}

/// The count of findings about one file, said as a phrase for a row's name.
pub(crate) fn count_phrase(count: usize) -> String {
    match count {
        1 => "1 private finding".to_owned(),
        count => format!("{count} private findings"),
    }
}

/// Who contributed a finding, when a plugin did: its name as it was then and
/// the run, in words. Never the reviewer's own finding, so the two cannot be
/// mistaken for each other by colour or position.
pub(crate) fn attribution(finding: &Finding) -> Option<String> {
    let origin = finding.origin()?;
    Some(format!(
        "From {} (plugin) · run {}",
        origin.title(),
        origin.run()
    ))
}

/// What the reviewer did to a contributed finding since it arrived, when they
/// changed its words. Its attribution is kept.
pub(crate) fn edited_note(finding: &Finding) -> Option<String> {
    let origin = finding.origin()?;
    finding.edited_by_reviewer().then(|| {
        format!(
            "Edited by you since {}'s run {}; the words are now yours, and it is still \
             attributed to that run.",
            origin.title(),
            origin.run()
        )
    })
}

/// What a card's buttons ask for, by finding.
pub(crate) type FindingHandler = Rc<dyn Fn(&FindingId, &mut Window, &mut App)>;

/// What a card's plugin action buttons ask for, by finding and action key.
pub(crate) type ActionHandler = Rc<dyn Fn(&FindingId, &str, &mut Window, &mut App)>;

/// One action a loaded plugin offers on a finding: its name, and who provides
/// it. Core draws the button; the plugin only answers the question it asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActionOffer {
    /// The action's key (`plugin/id`).
    pub(crate) key: String,
    pub(crate) title: String,
    /// The name of the plugin that provides it.
    pub(crate) provider: String,
}

/// What each button of a finding's card does.
#[derive(Clone)]
pub(crate) struct CardHandlers {
    pub(crate) edit: FindingHandler,
    pub(crate) remove: FindingHandler,
    /// Place an unmatched line finding on the line selected in the diff.
    pub(crate) place: FindingHandler,
    /// Keep an unmatched finding as it is.
    pub(crate) keep: FindingHandler,
    /// What the history says about each finding.
    pub(crate) marks: Marks,
    /// The actions loaded plugins offer on a finding, and what pressing one
    /// asks for.
    pub(crate) offers: Rc<Vec<ActionOffer>>,
    pub(crate) run: ActionHandler,
}

/// One finding as a card: the note that it is private, where it is, the
/// reviewer's words, and the things to do with it.
///
/// `scope` keeps the element identities of one place's cards distinct from
/// another's: the same finding is shown in the diff and in the draft list.
pub(crate) fn card(
    scope: &'static str,
    finding: &Finding,
    handlers: &CardHandlers,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut label = match finding.origin() {
        Some(origin) => format!(
            "Finding from {} (plugin, run {}) on {}: {}",
            origin.title(),
            origin.run(),
            place(finding),
            finding.text()
        ),
        None => format!("Private finding on {}: {}", place(finding), finding.text()),
    };
    let mark = handlers
        .marks
        .get(finding.id())
        .cloned()
        .unwrap_or_else(|| Mark {
            phrase: "never sent".to_owned(),
            notes: Vec::new(),
            has_copy: false,
        });
    let notes: Vec<String> = [
        edited_note(finding),
        update_note(finding),
        written_on_note(finding),
    ]
    .into_iter()
    .flatten()
    .chain(mark.notes.iter().cloned())
    .collect();
    if mark.has_copy && finding.origin().is_none() {
        // The words below speak of a copy that was sent: this is its original.
        label = label.replacen("Private finding on ", "Private original on ", 1);
    }
    for note in &notes {
        label.push_str(&format!(". {note}"));
    }
    let unmatched = finding.is_unmatched();
    let can_place = unmatched
        && matches!(finding.target(), FindingTarget::Line(..))
        && !finding.is_kept_unmatched();
    let can_keep = unmatched && !finding.is_kept_unmatched();
    let (edit, remove, place_here, keep) = (
        handlers.edit.clone(),
        handlers.remove.clone(),
        handlers.place.clone(),
        handlers.keep.clone(),
    );
    let ids = (
        finding.id().clone(),
        finding.id().clone(),
        finding.id().clone(),
        finding.id().clone(),
    );
    let button = |kind: &str, label: &'static str, name: &'static str| {
        Button::new(ElementId::Name(
            format!("proofread-{scope}-{kind}/{}", finding.id().as_str()).into(),
        ))
        .xsmall()
        .ghost()
        .label(label)
        .accessibility_label(name)
    };
    div()
        .id(ElementId::Name(
            format!("proofread-{scope}/{}", finding.id().as_str()).into(),
        ))
        .role(Role::Group)
        .test_support()
        .aria_label(label)
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .mx_2()
        .my_1()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(if unmatched {
            theme.warning
        } else {
            theme.border
        })
        .bg(theme.muted)
        .text_color(theme.foreground)
        .text_sm()
        .child(div().text_xs().text_color(theme.muted_foreground).child(
            match attribution(finding) {
                Some(from) if mark.has_copy => format!(
                    "{from} · private original · stays on this device · its copy: {} · {}",
                    mark.phrase,
                    place(finding)
                ),
                Some(from) => format!(
                    "{from} · private · on this device only · {} · {}",
                    mark.phrase,
                    place(finding)
                ),
                None if mark.has_copy => format!(
                    "Private original · stays on this device · its copy: {} · {}",
                    mark.phrase,
                    place(finding)
                ),
                None => format!("{PRIVATE_BASE} · {} · {}", mark.phrase, place(finding)),
            },
        ))
        .children(notes.into_iter().enumerate().map(|(index, note)| {
            div()
                .id(ElementId::Name(
                    format!("proofread-{scope}-note{index}/{}", finding.id().as_str()).into(),
                ))
                .role(Role::Label)
                .test_support()
                .aria_label(note.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(note)
        }))
        .child(div().min_w_0().child(finding.text().to_owned()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    button("edit", "Edit", "Edit this private finding")
                        .on_click(move |_: &ClickEvent, window, cx| edit(&ids.0, window, cx)),
                )
                .child(
                    button("remove", "Remove", "Remove this private finding")
                        .on_click(move |_: &ClickEvent, window, cx| remove(&ids.1, window, cx)),
                )
                .when(can_place, |this| {
                    this.child(
                        button(
                            "place",
                            "Place on selected line",
                            "Place this private finding on the line selected in the diff",
                        )
                        .on_click(move |_: &ClickEvent, window, cx| place_here(&ids.2, window, cx)),
                    )
                })
                .when(can_keep, |this| {
                    this.child(
                        button(
                            "keep",
                            "Keep as it is",
                            "Keep this private finding as it is, not placed on any line",
                        )
                        .on_click(move |_: &ClickEvent, window, cx| keep(&ids.3, window, cx)),
                    )
                })
                // A plugin's actions are named with their provider, in the
                // tooltip and the accessible name; core draws and orders them.
                .children(handlers.offers.iter().map(|offer| {
                    let (run, id, key) = (
                        handlers.run.clone(),
                        finding.id().clone(),
                        offer.key.clone(),
                    );
                    Button::new(ElementId::Name(
                        format!(
                            "proofread-{scope}-action/{}/{}",
                            finding.id().as_str(),
                            offer.key
                        )
                        .into(),
                    ))
                    .xsmall()
                    .ghost()
                    .label(offer.title.clone())
                    .accessibility_label(format!(
                        "{}: a finding action from {} (plugin), on this private finding",
                        offer.title, offer.provider
                    ))
                    .tooltip(crate::actions::provided(&offer.title, &offer.provider))
                    .on_click(move |_: &ClickEvent, window, cx| run(&id, &key, window, cx))
                })),
        )
        .into_any_element()
}

/// How many of `findings` are about `file`.
pub(crate) fn count_in_file(findings: &[Finding], file: &FileId) -> usize {
    findings
        .iter()
        .filter(|finding| {
            finding
                .shown_file()
                .is_some_and(|context| context.file() == file)
        })
        .count()
}

/// The identities of the findings that are about `file`.
pub(crate) fn ids_in_file(findings: &[Finding], file: &FileId) -> Vec<proofread_review::FindingId> {
    findings
        .iter()
        .filter(|finding| {
            finding
                .shown_file()
                .is_some_and(|context| context.file() == file)
        })
        .map(|finding| finding.id().clone())
        .collect()
}

/// What an update did to the forge selection, said where the reviewer decides:
/// which selected findings are no longer placed, and so were not carried.
pub(crate) fn released_words(released: &[String]) -> Option<String> {
    if released.is_empty() {
        return None;
    }
    let quoted: Vec<String> = released
        .iter()
        .map(|text| format!("“{}”", crate::discussion::first_words(text, 40)))
        .collect();
    let (count, verb) = match released.len() {
        1 => ("1 finding".to_owned(), "is no longer placed and was"),
        count => (format!("{count} findings"), "are no longer placed and were"),
    };
    Some(format!(
        "{count} in the GitHub review before the update {verb} left out of it: {}. A finding \
         with no line cannot be sent to GitHub; place {} on a line to send {}.",
        quoted.join(", "),
        if released.len() == 1 { "it" } else { "them" },
        if released.len() == 1 { "it" } else { "them" }
    ))
}

/// Why a plugin has no finding under `key` in the draft, said truthfully from
/// what the draft remembers: another plugin's, withdrawn, undone with its run,
/// never contributed, or (when old runs are no longer itemized) not known.
fn absent_key(draft: &proofread_review::ReviewDraft, plugin: &str, key: &str) -> String {
    use proofread_review::RunEffect;
    let mine = |run: &&proofread_review::RunRecord| run.plugin == plugin;
    for run in draft.runs().iter().rev().filter(mine) {
        let Some(effects) = &run.effects else {
            continue;
        };
        for effect in effects {
            match effect {
                RunEffect::Withdrew { before }
                    if before.origin().is_some_and(|o| o.key() == key) && run.undone.is_none() =>
                {
                    return format!(
                        "this analyzer contributed that finding but has since withdrawn it \
                         (run {})",
                        run.number
                    );
                }
                RunEffect::Added { key: added, .. } if added == key && run.undone.is_some() => {
                    return format!(
                        "that finding was contributed by run {}, which was undone, so it is gone",
                        run.number
                    );
                }
                _ => {}
            }
        }
    }
    if let Some((other, _)) = draft
        .saved_contributions()
        .find(|(held, held_key)| *held != plugin && *held_key == key)
    {
        return format!(
            "that finding was contributed by another plugin ({other}), not by this one"
        );
    }
    let itemized = draft
        .runs()
        .iter()
        .filter(mine)
        .all(|run| run.effects.is_some())
        && draft
            .runs()
            .first()
            .is_none_or(|run| run.number == 1 || run.plugin != plugin);
    if itemized {
        "this analyzer never contributed a finding with that key".to_owned()
    } else {
        "this analyzer has no finding with that key now (its earlier runs are no longer \
         itemized, so it is not known whether it contributed one)"
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::Step;
    use proofread_extensions::ContributedFinding;
    use proofread_review::{ChangedFile, ComparisonId, Content, FileSide, Snapshot, SnapshotId};

    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("a"), "main"),
            Snapshot::new(SnapshotId::new("b"), "topic"),
            [ChangedFile::new(
                FileId::new("a.txt"),
                FileSide::present("a.txt", Content::text("1\n2\n")),
                FileSide::present("a.txt", Content::text("1\n3\n")),
            )],
        )
    }

    fn scope() -> ReviewScope {
        ReviewScope {
            key: ReviewKey::new(ReviewSourceId::new("s"), ReviewId::new("r")),
            base_revision: "a".into(),
            head_revision: "b".into(),
        }
    }

    fn who(run: u64) -> Contributor {
        Contributor {
            plugin: "p".into(),
            title: "P".into(),
            run,
            at: 100 + run,
        }
    }

    fn open() -> Findings {
        let mut findings = Findings::with_store(None, Journal::default());
        findings.follow(Some(scope()));
        findings
    }

    fn item(key: &str, text: &str) -> ContributedFinding {
        ContributedFinding {
            key: key.into(),
            text: text.into(),
            target: FindingTarget::Comparison,
        }
    }

    fn context() -> ComparisonContext {
        ComparisonContext::new(&comparison(), "a", "b")
    }

    #[test]
    fn a_key_offered_again_updates_an_untouched_finding_and_the_same_words_are_no_effect() {
        let mut findings = open();
        let first = findings.contribute(&[item("k", "one")], &[], &context(), &who(1));
        assert_eq!((first.added, first.effects.len()), (1, 1));
        let same = findings.contribute(&[item("k", "one")], &[], &context(), &who(2));
        assert_eq!((same.kept, same.updated, same.effects.len()), (1, 0, 0));
        let changed = findings.contribute(&[item("k", "two")], &[], &context(), &who(3));
        assert_eq!((changed.updated, changed.left), (1, 0));
        let held = findings.draft().unwrap().findings()[0].clone();
        assert_eq!(held.text(), "two");
        assert_eq!(held.origin().unwrap().run(), 3);
        assert!(matches!(
            &changed.effects[0],
            RunEffect::Updated { before, .. } if before.text() == "one"
        ));
    }

    #[test]
    fn the_touched_rule_edited_or_removed_is_never_overwritten_but_leaving_out_is_not_touching() {
        let mut findings = open();
        findings.contribute(
            &[
                item("edited", "a"),
                item("left out", "b"),
                item("removed", "c"),
            ],
            &[],
            &context(),
            &who(1),
        );
        let ids: Vec<FindingId> = findings
            .draft()
            .unwrap()
            .findings()
            .iter()
            .map(|f| f.id().clone())
            .collect();
        findings.edit(&ids[0], "mine").unwrap();
        findings.leave_out(Destination::Forge, &ids[1]).unwrap();
        findings.leave_out(Destination::Handoff, &ids[1]).unwrap();
        findings.remove(&ids[2]);
        let tally = findings.contribute(
            &[
                item("edited", "a2"),
                item("left out", "b2"),
                item("removed", "c2"),
            ],
            &[],
            &context(),
            &who(2),
        );
        assert_eq!(
            (tally.updated, tally.left, tally.added),
            (1, 2, 0),
            "a finding the reviewer only left out is still the run's to update"
        );
        let held = findings.draft().unwrap().findings();
        assert_eq!(held.len(), 2);
        assert_eq!(held[0].text(), "mine");
        assert_eq!(held[1].text(), "b2");
        assert!(matches!(
            &tally.effects[0],
            RunEffect::Disagreed { text, .. } if text == "a2"
        ));
        assert_eq!(tally.effects.len(), 2, "a removed one has nothing to say");
        assert_eq!(
            findings.inclusion(Destination::Forge, &ids[1]),
            Some(Inclusion::LeftOut),
            "an update keeps the choice"
        );
    }

    #[test]
    fn a_withdrawal_removes_an_untouched_finding_keeps_a_touched_one_and_refuses_unknown_keys() {
        let mut findings = open();
        findings.contribute(
            &[item("a", "one"), item("b", "two")],
            &[],
            &context(),
            &who(1),
        );
        let b = findings.draft().unwrap().findings()[1].id().clone();
        findings.edit(&b, "two, mine").unwrap();
        let own = findings
            .add("reviewer's", context(), FindingTarget::Comparison)
            .unwrap();
        let tally = findings.contribute(
            &[],
            &["a".into(), "b".into(), "ghost".into()],
            &context(),
            &who(2),
        );
        assert_eq!((tally.withdrawn, tally.left), (1, 1));
        assert_eq!(tally.refused_items.len(), 1);
        assert!(tally.refused_items[0].contains("never contributed"));
        let ids: Vec<&FindingId> = findings
            .draft()
            .unwrap()
            .findings()
            .iter()
            .map(Finding::id)
            .collect();
        assert_eq!(ids, vec![&b, &own]);
        // Withdrawn means forgotten: the plugin may contribute it again.
        let again = findings.contribute(&[item("a", "one")], &[], &context(), &who(3));
        assert_eq!(again.added, 1);
        // Another plugin's key is not this plugin's to withdraw.
        let other = Contributor {
            plugin: "q".into(),
            ..who(4)
        };
        let tally = findings.contribute(&[], &["a".into()], &context(), &other);
        assert_eq!((tally.withdrawn, tally.refused_items.len()), (0, 1));
    }

    fn record_of(
        number: u64,
        plugin: &str,
        effects: Option<Vec<RunEffect>>,
        undone: bool,
    ) -> RunRecord {
        RunRecord {
            number,
            plugin: plugin.into(),
            title: plugin.into(),
            analyzer: "lint".into(),
            started: 1,
            finished: 2,
            comparison: proofread_review::ComparisonId::new("c"),
            base_revision: "a".into(),
            head_revision: "b".into(),
            outcome: proofread_review::RunOutcome::Applied,
            findings_added: 0,
            findings_kept: 0,
            findings_refused: 0,
            marks_recorded: 0,
            marks_present: 0,
            marks_refused_off: 0,
            notes: Vec::new(),
            findings_updated: 0,
            findings_withdrawn: 0,
            findings_left: 0,
            marks_held: 0,
            effects,
            effects_omitted: 0,
            undone: undone.then(|| proofread_review::RunUndone {
                at: 3,
                done: Vec::new(),
                kept: Vec::new(),
                not_done: Vec::new(),
            }),
        }
    }

    #[test]
    fn each_reason_a_withdrawal_is_refused_is_true_for_its_case() {
        let mut findings = open();
        let other = |run| Contributor {
            plugin: "q".into(),
            ..who(run)
        };
        // Contributed, then withdrawn by a later run.
        let first = findings.contribute(
            &[item("gone", "x"), item("undone", "y"), item("mine", "z")],
            &[],
            &context(),
            &who(1),
        );
        findings.record_run_in(
            &scope(),
            record_of(1, "p", Some(first.effects.clone()), false),
        );
        let second = findings.contribute(&[], &["gone".into()], &context(), &who(2));
        findings.record_run_in(&scope(), record_of(2, "p", Some(second.effects), false));
        // Contributed by a run that was then undone.
        let third = findings.contribute(&[item("late", "w")], &[], &context(), &who(3));
        let late = findings
            .draft()
            .unwrap()
            .findings()
            .last()
            .unwrap()
            .id()
            .clone();
        findings.undo_steps(&[(Step::RemoveFinding(late), String::new())], None);
        findings.record_run_in(&scope(), record_of(3, "p", Some(third.effects), true));
        // Another plugin's key.
        findings.contribute(&[item("theirs", "t")], &[], &context(), &other(4));
        // Removed by the reviewer.
        let mine = findings
            .draft()
            .unwrap()
            .findings()
            .iter()
            .find(|f| f.text() == "z")
            .unwrap()
            .id()
            .clone();
        findings.remove(&mine);

        let tally = findings.contribute(
            &[],
            &[
                "gone".into(),
                "late".into(),
                "theirs".into(),
                "ghost".into(),
                "mine".into(),
            ],
            &context(),
            &who(5),
        );
        let reasons = &tally.refused_items;
        assert_eq!(reasons.len(), 4, "{reasons:?}");
        assert!(reasons[0].contains("since withdrawn"), "{}", reasons[0]);
        assert!(reasons[1].contains("was undone"), "{}", reasons[1]);
        assert!(reasons[2].contains("another plugin"), "{}", reasons[2]);
        assert!(reasons[3].contains("never contributed"), "{}", reasons[3]);
        assert_eq!(tally.left, 1, "the reviewer's removal is left, not refused");
        for reason in &reasons[..3] {
            assert!(!reason.contains("never contributed"), "{reason}");
        }
        // Old runs that are no longer itemized cannot support "never".
        findings.record_run_in(&scope(), record_of(1, "p", None, false));
        let tally = findings.contribute(&[], &["ghost".into()], &context(), &who(6));
        assert!(!tally.refused_items[0].contains("never contributed"));
    }

    #[test]
    fn nothing_is_withdrawn_by_absence() {
        let mut findings = open();
        findings.contribute(&[item("a", "one")], &[], &context(), &who(1));
        let tally = findings.contribute(&[], &[], &context(), &who(2));
        assert_eq!(
            (tally.withdrawn, tally.updated, tally.effects.len()),
            (0, 0, 0)
        );
        assert_eq!(findings.draft().unwrap().findings().len(), 1);
    }

    #[test]
    fn at_most_the_bounded_number_of_revisions_are_applied_the_rest_refused() {
        let mut findings = open();
        let many: Vec<_> = (0..MAX_RUN_REVISIONS + 3)
            .map(|n| item(&format!("k{n}"), "old"))
            .collect();
        findings.contribute(&many, &[], &context(), &who(1));
        let changed: Vec<_> = (0..MAX_RUN_REVISIONS + 3)
            .map(|n| item(&format!("k{n}"), "new"))
            .collect();
        let tally = findings.contribute(&changed, &[], &context(), &who(2));
        assert_eq!(tally.updated, MAX_RUN_REVISIONS);
        assert_eq!(tally.refused_items.len(), 3);
        assert_eq!(tally.effects.len(), MAX_RUN_REVISIONS);
    }

    #[test]
    fn an_undo_that_cannot_be_saved_leaves_the_draft_exactly_as_it_was() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::TempDir::new().unwrap();
        let state = crate::state::StateStore::at(dir.path().join("workspace.json"));
        let store = DraftStore::beside(&state);
        let mut findings = Findings::with_store(Some(store), Journal::default());
        findings.follow(Some(scope()));
        findings.contribute(&[item("a", "one")], &[], &context(), &who(1));
        let id = findings.draft().unwrap().findings()[0].id().clone();
        let before = findings.draft().unwrap().clone();
        let drafts = dir.path().join("drafts");
        std::fs::set_permissions(&drafts, std::fs::Permissions::from_mode(0o500)).unwrap();
        let applied = findings.undo_steps(
            &[(Step::RemoveFinding(id), "remove the finding a".into())],
            None,
        );
        std::fs::set_permissions(&drafts, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(applied.done.is_empty(), "{applied:?}");
        assert!(
            applied
                .failed
                .iter()
                .any(|line| line.contains("could not be saved")),
            "{applied:?}"
        );
        assert_eq!(findings.draft().unwrap(), &before, "put back as it was");
    }

    #[test]
    fn a_step_said_as_done_reads_in_the_past() {
        assert_eq!(past("remove the finding x"), "Removed the finding x");
        assert_eq!(past("put back the finding x"), "Put back the finding x");
    }
}
