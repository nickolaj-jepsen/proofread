use std::rc::Rc;

use proofread_comparison::Side;
use proofread_review::{
    CarryReport, Comparison, ComparisonContext, ComposerPlace, Delivered, Delivery, Destination,
    DraftError, FileId, Finding, FindingId, FindingOrigin, FindingTarget, Inclusion, ReviewDraft,
    RunEffect, RunRecord,
};
use proofread_review::{MAX_RUN_EFFECTS, MAX_RUN_REVISIONS, MAX_RUN_TEXT, MAX_UNDO_LINES};
use proofread_review_id::ReviewKey;

use crate::publications::{Journal, Ledger};
use crate::scope::ReviewScope;
use crate::standing::Standing;
use proofread_review_store::DraftStore;
use proofread_ui_findings::finding_card::{Stand, Stands};
use proofread_ui_findings::words::side_word;

pub(crate) struct Contributor {
    pub(crate) plugin: String,
    pub(crate) title: String,
    pub(crate) run: u64,
    pub(crate) at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Contributed {
    pub(crate) added: usize,
    pub(crate) updated: usize,
    pub(crate) withdrawn: usize,
    pub(crate) kept: usize,
    pub(crate) left: usize,
    pub(crate) full: usize,
    pub(crate) refused: usize,
    pub(crate) refused_items: Vec<String>,
    pub(crate) effects: Vec<RunEffect>,
    pub(crate) omitted: usize,
}

impl Contributed {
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

pub(crate) struct Finish {
    pub(crate) number: u64,
    pub(crate) at: u64,
    pub(crate) done_before: Vec<String>,
    pub(crate) kept: Vec<String>,
    pub(crate) not_done: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct UndoApplied {
    pub(crate) done: Vec<String>,
    pub(crate) failed: Vec<String>,
    pub(crate) finished: bool,
}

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Touched {
    pub(crate) edited: bool,
    pub(crate) sent: bool,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DraftUndo {
    RemoveFinding(FindingId),
    RestoreRevised(Box<Finding>),
    PutBack(Box<Finding>),
}

#[derive(Debug)]
pub(crate) enum SaveFindingError {
    Invalid(DraftError),
    NotSaved,
}

#[derive(Default)]
pub(crate) struct Findings {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    draft: Option<ReviewDraft>,
    notice: Option<String>,
    ledger: Ledger,
    released_by_update: Vec<String>,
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

    pub(crate) fn store(&self) -> Option<DraftStore> {
        self.store.clone()
    }

    pub(crate) fn released_by_update(&self) -> &[String] {
        &self.released_by_update
    }

    pub(crate) fn acknowledge_released(&mut self) {
        self.released_by_update.clear();
    }

    pub(crate) fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub(crate) fn ledger_mut(&mut self) -> &mut Ledger {
        &mut self.ledger
    }

    pub(crate) fn stands(&self, of_files: bool) -> Stands {
        let stands = self
            .draft
            .iter()
            .flat_map(|draft| draft.findings())
            .map(|finding| {
                let standing = self.ledger.standing(finding.id());
                let mut stand = Stand {
                    words: "Not sent".to_owned(),
                    of_files,
                    ..Stand::default()
                };
                if let Some((record, _)) = standing.sent.first() {
                    stand.words = format!(
                        "On {} since {}",
                        record.provider_title,
                        proofread_clock::describe_date(record.at())
                    );
                    stand.link = Some(record.link().to_owned());
                    stand.provider = Some(record.provider_title.clone());
                    if standing.sent.len() > 1 {
                        stand
                            .notes
                            .push(format!("Sent {} times.", standing.sent.len()));
                    }
                    if standing.edited_since(finding.text())
                        && let Some((record, copy)) = standing.sent.last()
                    {
                        stand.notes.push(format!(
                            "Edited since it was sent. The copy on {} still says: {}",
                            record.provider_title,
                            copy.text.replace('\n', " ")
                        ));
                    }
                } else if !standing.uncertain.is_empty() {
                    stand.words = "Not confirmed".to_owned();
                }
                for record in &standing.uncertain {
                    stand.notes.push(format!(
                        "An attempt on {} to send it to {} got no answer, so it may be on {}. \
                         Check the pull request: {}",
                        proofread_clock::describe_time(record.attempted_at),
                        record.provider_title,
                        record.provider_title,
                        record.address
                    ));
                }
                let waiting = ComposerPlace::Finding(finding.id().clone());
                if self.unsaved(&waiting).is_some() {
                    stand.notes.push(
                        "New words for this finding are waiting: Edit offers them.".to_owned(),
                    );
                }
                (finding.id().clone(), stand)
            })
            .collect();
        Rc::new(stands)
    }

    pub(crate) fn standing(&self, id: &FindingId) -> Standing {
        self.ledger.standing(id)
    }

    pub(crate) fn unsent_count(&self) -> usize {
        self.draft
            .iter()
            .flat_map(|draft| draft.findings())
            .filter(|finding| {
                let standing = self.ledger.standing(finding.id());
                standing.sent.is_empty() && standing.uncertain.is_empty()
            })
            .count()
    }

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
        let _ = self.flush_unsaved();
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

    pub(crate) fn key(&self) -> Option<&ReviewKey> {
        self.scope.as_ref().map(|scope| &scope.key)
    }

    pub(crate) fn draft(&self) -> Option<&ReviewDraft> {
        self.draft.as_ref()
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

    #[cfg(test)]
    pub(crate) fn edit(&mut self, id: &FindingId, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.edit(id, text)?;
        self.keep();
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: &FindingId) -> Option<Finding> {
        let removed = self.draft.as_mut()?.remove(id)?;
        self.keep();
        Some(removed)
    }

    pub(crate) fn save_new(
        &mut self,
        place: &ComposerPlace,
        text: &str,
        against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<FindingId, SaveFindingError> {
        self.save_composed(place, |draft| draft.add(text, against, target))
    }

    pub(crate) fn save_edit(
        &mut self,
        place: &ComposerPlace,
        id: &FindingId,
        text: &str,
    ) -> Result<(), SaveFindingError> {
        self.save_composed(place, |draft| draft.edit(id, text))
    }

    fn save_composed<T>(
        &mut self,
        place: &ComposerPlace,
        change: impl FnOnce(&mut ReviewDraft) -> Result<T, DraftError>,
    ) -> Result<T, SaveFindingError> {
        // Publish to the session only after both file changes succeeded. On an
        // error the open editor still owns its words and the same finding id
        // will be used on retry. Hosts with no store are explicitly in-memory.
        let mut next = self
            .draft
            .clone()
            .ok_or(SaveFindingError::Invalid(DraftError::Missing))?;
        let value = change(&mut next).map_err(SaveFindingError::Invalid)?;
        next.discard_unsaved(place);
        if let Some(store) = &self.store {
            store.save(&next).map_err(|_| SaveFindingError::NotSaved)?;
        }
        self.draft = Some(next);
        self.unsaved_changed = false;
        self.notice = None;
        Ok(value)
    }

    pub(crate) fn unsaved(&self, place: &ComposerPlace) -> Option<&str> {
        self.draft.as_ref()?.unsaved(place)
    }

    pub(crate) fn unsaved_places(&self) -> Vec<ComposerPlace> {
        self.draft
            .iter()
            .flat_map(|draft| draft.unsaved_places())
            .map(|(place, _)| place.clone())
            .collect()
    }

    /// Hold the words typed at `place` in memory: a write for every keystroke
    /// would be a write for every letter.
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

    pub(crate) fn discard_unsaved(&mut self, place: &ComposerPlace) {
        if let Some(draft) = self.draft.as_mut() {
            draft.discard_unsaved(place);
            self.unsaved_changed = false;
            self.keep();
        }
    }

    pub(crate) fn flush_unsaved(&mut self) -> Result<(), ()> {
        if !self.unsaved_changed {
            return Ok(());
        }
        self.write_draft()?;
        self.unsaved_changed = false;
        Ok(())
    }

    pub(crate) fn held(&self) -> Delivered {
        let mut held = Delivered::none();
        let Some(draft) = &self.draft else {
            return held;
        };
        let drafted: std::collections::BTreeSet<&FindingId> =
            draft.findings().iter().map(Finding::id).collect();
        for record in self.ledger.records() {
            let delivery = if record.is_sent() {
                Delivery::Sent
            } else if record.is_uncertain() {
                Delivery::NotConfirmed
            } else {
                continue;
            };
            for copy in &record.findings {
                if drafted.contains(&copy.finding) {
                    held.hold(copy.finding.clone(), delivery);
                }
            }
        }
        held
    }

    pub(crate) fn inclusion(&self, destination: Destination, id: &FindingId) -> Option<Inclusion> {
        self.draft
            .as_ref()?
            .inclusion(destination, id, &self.held())
    }

    pub(crate) fn selected(&self, destination: Destination) -> Vec<&Finding> {
        self.draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft.selected(destination, &self.held()))
    }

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

    pub(crate) fn settle_hand_again(&mut self) {
        if let Some(draft) = self.draft.as_mut() {
            draft.settle_hand_again();
        }
    }

    pub(crate) fn mark_handed_off(&mut self, ids: &[FindingId], at: u64) {
        if let Some(draft) = self.draft.as_mut() {
            draft.mark_handed_off(ids, at);
            self.keep();
        }
    }

    pub(crate) fn set_outcome(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Handoff, text)?;
        self.keep();
        Ok(())
    }

    pub(crate) fn settle_send_again(&mut self, ids: &[FindingId]) {
        if let Some(draft) = self.draft.as_mut() {
            draft.settle_send_again(ids);
        }
    }

    pub(crate) fn set_summary(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Forge, text)?;
        self.keep();
        Ok(())
    }

    pub(crate) fn take_run_number(&mut self) -> Option<u64> {
        let number = self.draft.as_mut()?.take_run_number();
        self.keep();
        Some(number)
    }

    pub(crate) fn standings(&self) -> std::collections::BTreeMap<FindingId, Standing> {
        self.draft
            .iter()
            .flat_map(|draft| draft.findings())
            .map(|finding| (finding.id().clone(), self.ledger.standing(finding.id())))
            .collect()
    }

    pub(crate) fn undo_steps(
        &mut self,
        steps: &[(DraftUndo, String)],
        finish: Option<Finish>,
    ) -> UndoApplied {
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
                DraftUndo::RemoveFinding(id) => match draft.remove(id) {
                    Some(removed) => {
                        if let Some(origin) = removed.origin() {
                            draft.forget_contribution(origin.plugin(), origin.key());
                        }
                        Ok(())
                    }
                    None => Err("it is no longer in the draft"),
                },
                DraftUndo::RestoreRevised(before) => draft
                    .put_back_revised((**before).clone())
                    .map_err(|_| "it is no longer in the draft"),
                DraftUndo::PutBack(before) => draft.put_back((**before).clone()).map_err(|why| {
                    if why == DraftError::Full {
                        "the draft holds as many findings as it can"
                    } else {
                        "a finding with that identity is already there"
                    }
                }),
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

    pub(crate) fn touched(&self, finding: &Finding) -> Touched {
        let standing = self.ledger.standing(finding.id());
        Touched {
            edited: finding.edited_by_reviewer(),
            sent: standing.was_sent(),
            unconfirmed: !standing.uncertain.is_empty(),
        }
    }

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

    pub(crate) fn carry_out_of(
        &mut self,
        part: &Comparison,
        whole: &Comparison,
        against: &ComparisonContext,
    ) {
        let carried = self
            .draft
            .as_mut()
            .is_some_and(|draft| draft.carry_out_of(part, whole, against));
        if carried {
            self.keep();
        }
    }

    pub(crate) fn keep_unmatched(&mut self, id: &FindingId) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.keep_unmatched(id)?;
        self.keep();
        Ok(())
    }

    pub(crate) fn place_on_lines(
        &mut self,
        id: &FindingId,
        comparison: &Comparison,
        against: &ComparisonContext,
        file: &FileId,
        side: Side,
        lines: std::ops::RangeInclusive<usize>,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.place_on_lines(id, comparison, against, file, side, lines)?;
        self.keep();
        Ok(())
    }

    /// Composer saves use `save_composed` instead: a failed save must leave the
    /// editor available for retry.
    fn keep(&mut self) {
        let _ = self.write_draft();
    }

    /// A host with no store keeps it in memory only; that is supported, and not
    /// a failed write.
    fn write_draft(&mut self) -> Result<(), ()> {
        let (Some(store), Some(draft)) = (&self.store, &self.draft) else {
            return Ok(());
        };
        match store.save(draft) {
            Ok(()) => {
                self.notice = None;
                Ok(())
            }
            Err(_) => {
                self.notice = Some(
                    "This draft could not be saved on this device. It is kept for this session."
                        .to_owned(),
                );
                Err(())
            }
        }
    }
}

fn target_place(target: &FindingTarget) -> String {
    match target {
        FindingTarget::Comparison => "the whole comparison".to_owned(),
        FindingTarget::File(file) => format!("file {}", file.path()),
        FindingTarget::Line(file, line) => format!(
            "{} of {} ({} side)",
            proofread_review::lines_words(line.first(), line.line()),
            file.path(),
            side_word(line.side())
        ),
        _ => "an unknown place".to_owned(),
    }
}

pub(crate) fn written_against(finding: &Finding, of_files: bool) -> String {
    let against = finding.written_against();
    let short = |revision: &str| revision.chars().take(7).collect::<String>();
    let base = short(against.base_revision());
    let mut text = if of_files {
        format!("Written against uncommitted files on {base}")
    } else {
        format!(
            "Written against {base} → {}",
            short(against.head_revision())
        )
    };
    if let FindingTarget::Line(_, line) = finding.target() {
        let which = if line.above().is_empty() {
            "line"
        } else {
            "lines"
        };
        text.push_str(&format!(" · the {which} said: {}", line.said()));
    }
    text
}

pub(crate) fn released_words(released: &[String]) -> Option<String> {
    if released.is_empty() {
        return None;
    }
    let quoted: Vec<String> = released
        .iter()
        .map(|text| {
            format!(
                "“{}”",
                proofread_ui_discussion::discussion::first_words(text, 40)
            )
        })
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
    use proofread_extensions::ContributedFinding;
    use proofread_review::{
        ChangedFile, ComparisonId, Content, FileSide, ReviewId, ReviewSourceId, Snapshot,
        SnapshotId,
    };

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
            key: proofread_review::ReviewKey::new(ReviewSourceId::new("s"), ReviewId::new("r")),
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
        let again = findings.contribute(&[item("a", "one")], &[], &context(), &who(3));
        assert_eq!(again.added, 1);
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
    fn what_is_held_is_what_each_findings_standing_says() {
        use crate::publications::tests::record;
        use proofread_review_store::{PublishedCopy, State};

        const STATES: [State; 3] = [State::Confirmed, State::NotConfirmed, State::NotSubmitted];
        let key = scope().key;
        let mut seed = 5_u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let mut seen = [0; 3];
        for round in 0..200 {
            let mut findings = open();
            let items: Vec<ContributedFinding> = (0..6)
                .map(|number| item(&format!("k{number}"), "one"))
                .collect();
            findings.contribute(&items, &[], &context(), &who(1));
            let mut ids: Vec<FindingId> = findings
                .draft()
                .unwrap()
                .findings()
                .iter()
                .map(|finding| finding.id().clone())
                .collect();
            assert_eq!(ids.len(), 6);
            // Sent once, and removed from the draft since.
            ids.push(FindingId::new("gone"));
            let records = (0..next(5))
                .map(|number| {
                    let mut record = record(&format!("r{number}"), STATES[next(3)]);
                    record.findings = ids
                        .iter()
                        .filter(|_| next(3) == 0)
                        .map(|id| PublishedCopy {
                            finding: id.clone(),
                            ..record.findings[0].clone()
                        })
                        .collect();
                    record
                })
                .collect();
            findings.ledger_mut().adopt(&key, records);
            let mut expected = Delivered::none();
            for finding in findings.draft().unwrap().findings() {
                let standing = findings.standing(finding.id());
                if standing.was_sent() {
                    expected.hold(finding.id().clone(), Delivery::Sent);
                    seen[0] += 1;
                }
                if !standing.uncertain.is_empty() {
                    expected.hold(finding.id().clone(), Delivery::NotConfirmed);
                    seen[1] += 1;
                }
                seen[2] += usize::from(standing.was_sent() && !standing.uncertain.is_empty());
            }
            assert_eq!(findings.held(), expected, "round {round}");
        }
        assert!(seen.iter().all(|count| *count > 0), "{seen:?}");
    }

    #[test]
    fn each_reason_a_withdrawal_is_refused_is_true_for_its_case() {
        let mut findings = open();
        let other = |run| Contributor {
            plugin: "q".into(),
            ..who(run)
        };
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
        let third = findings.contribute(&[item("late", "w")], &[], &context(), &who(3));
        let late = findings
            .draft()
            .unwrap()
            .findings()
            .last()
            .unwrap()
            .id()
            .clone();
        findings.undo_steps(&[(DraftUndo::RemoveFinding(late), String::new())], None);
        findings.record_run_in(&scope(), record_of(3, "p", Some(third.effects), true));
        findings.contribute(&[item("theirs", "t")], &[], &context(), &other(4));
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

    #[cfg(unix)]
    #[test]
    fn an_undo_that_cannot_be_saved_leaves_the_draft_exactly_as_it_was() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::TempDir::new().unwrap();
        let state = crate::state::StateStore::at(dir.path().join("workspace.json"));
        let store = crate::review_files::drafts(&state);
        let mut findings = Findings::with_store(Some(store), Journal::default());
        findings.follow(Some(scope()));
        findings.contribute(&[item("a", "one")], &[], &context(), &who(1));
        let id = findings.draft().unwrap().findings()[0].id().clone();
        let before = findings.draft().unwrap().clone();
        let drafts = dir.path().join("drafts");
        std::fs::set_permissions(&drafts, std::fs::Permissions::from_mode(0o500)).unwrap();
        let applied = findings.undo_steps(
            &[(DraftUndo::RemoveFinding(id), "remove the finding a".into())],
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
