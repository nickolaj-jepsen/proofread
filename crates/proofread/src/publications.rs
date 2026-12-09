//! What this device sent to a forge, apart from the private originals.
//!
//! A submission attempt record holds the *published copy*: the exact summary
//! and comments as they were sent, where, against which revisions, as which
//! account, and when. It is written once and never recomputed from a finding, so editing or removing the
//! private original leaves it as it was. Nothing here retracts anything on the
//! forge: deleting a finding, or a record, changes only this device.
//!
//! The records and the file they are kept in (`publications/<digest>.json`,
//! versioned, bounded, replaced atomically; an unreadable file is kept as it
//! is and reported, never read as empty) belong to `proofread-review-store`.
//! Here are the words a record reads in, and the journal and ledger the
//! window keeps.
//!
//! An attempt is written *before* its request leaves the application
//! ([`State::Pending`]) and settled when the answer arrives. An attempt found
//! unsettled when a review is opened was cut off (the application ended while
//! the forge held the answer) and is [`State::NotConfirmed`]: it is not known
//! whether the forge received it. Only the reviewer can settle that, after
//! checking the pull request; it is never guessed.

use proofread_review::{FindingId, ReviewKey, Side};
pub(crate) use proofread_review_store::{
    By, Loaded, Place, PublicationStore, PublishedCopy, State, SubmissionAttempt,
};

use crate::review_files;
use crate::state::StateStore;

/// The publication records that belong to the application state at `state`.
pub(crate) fn beside(state: &StateStore) -> PublicationStore {
    PublicationStore::new(review_files::beside(state, PublicationStore::DIRECTORY))
}

/// Where it went, in words.
pub(crate) fn place_words(place: &Place) -> String {
    match place {
        Place::Comparison => "the whole comparison, in the summary".to_owned(),
        Place::File { path } => format!("file {path}, in the summary"),
        Place::Line { path, side, line } => match side {
            Side::Modified => format!("{path}, line {line}"),
            Side::Original => format!("{path}, line {line}, original side"),
        },
    }
}

/// What one finding's standing is, from the records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Each confirmed publication that carries it, oldest first.
    pub(crate) sent: Vec<(SubmissionAttempt, PublishedCopy)>,
    /// Each attempt that may have carried it and is not confirmed.
    pub(crate) uncertain: Vec<SubmissionAttempt>,
}

impl Standing {
    pub(crate) fn of(records: &[SubmissionAttempt], finding: &FindingId) -> Self {
        let mut standing = Self::default();
        for record in records {
            let Some(copy) = record.findings.iter().find(|copy| copy.finding == *finding) else {
                continue;
            };
            if record.is_sent() {
                standing.sent.push((record.clone(), copy.clone()));
            } else if record.is_uncertain() {
                standing.uncertain.push(record.clone());
            }
        }
        standing
    }

    /// Whether the finding went to the forge, as far as is known.
    pub(crate) fn was_sent(&self) -> bool {
        !self.sent.is_empty()
    }

    /// Whether the finding's words are not the words last sent.
    pub(crate) fn edited_since(&self, text: &str) -> bool {
        self.sent.last().is_some_and(|(_, copy)| copy.text != text)
    }

    /// What the reviewer must read before sending it again, when anything.
    pub(crate) fn resend_warning(&self) -> Option<String> {
        let mut words = Vec::new();
        if let Some((record, _)) = self.sent.last() {
            words.push(format!(
                "Already sent to {} on {}. Sending it again posts a second copy; {} is not \
                 asked to deduplicate.",
                record.provider_title,
                crate::coverage::describe_time(record.at()),
                record.provider_title
            ));
        }
        if let Some(record) = self.uncertain.last() {
            words.push(format!(
                "An earlier attempt on {} to send it may have reached {}. Check the pull request \
                 ({}) first, and settle that attempt in the publication history.",
                crate::coverage::describe_time(record.attempted_at),
                record.provider_title,
                record.address
            ));
        }
        (!words.is_empty()).then(|| words.join(" "))
    }
}

/// How a record reads at the top of a history row: a symbol and words, so a
/// state is never colour alone.
pub(crate) fn state_words(record: &SubmissionAttempt) -> String {
    let title = &record.provider_title;
    match (record.state, record.by) {
        (State::Confirmed, By::Forge) => format!("Sent to {title} · confirmed by {title}"),
        (State::Confirmed, By::Reviewer) => {
            format!("Sent to {title} · recorded by you, not confirmed by {title}")
        }
        (State::NotSubmitted, By::Forge) => {
            format!("Not submitted · {title} did not accept it, nothing was published")
        }
        (State::NotSubmitted, By::Reviewer) => {
            format!("Not submitted · you checked: it is not on {title}")
        }
        (State::NotConfirmed | State::Pending, _) => {
            format!("Not confirmed · it is not known whether {title} received it")
        }
    }
}

/// The symbol that goes with [`state_words`] in a history row, as the name of
/// one of the Kit's icons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StateSymbol {
    Sent,
    NotSubmitted,
    NotConfirmed,
}

/// Which symbol a record's row carries.
pub(crate) fn state_symbol(record: &SubmissionAttempt) -> StateSymbol {
    match record.state {
        State::Confirmed => StateSymbol::Sent,
        State::NotSubmitted => StateSymbol::NotSubmitted,
        State::NotConfirmed | State::Pending => StateSymbol::NotConfirmed,
    }
}

// ---------------------------------------------------------------------------
// The journal: the one place attempts are written and settled.

/// How an attempt ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The forge accepted it.
    Confirmed {
        review_id: Option<String>,
        url: Option<String>,
        at: u64,
    },
    /// The forge answered and did not accept it.
    NotSubmitted(String),
    /// No answer was read.
    NotConfirmed(String),
}

#[derive(Default)]
struct Inner {
    store: Option<PublicationStore>,
    /// The review the next attempt belongs to.
    aimed: Option<ReviewKey>,
    /// The attempt this process has sent and not yet settled, and whose
    /// history it belongs to. An answer settles this one and no other.
    in_flight: Option<(String, ReviewKey)>,
    sequence: u64,
}

/// Records an attempt before it is sent and settles it when it ends.
///
/// It is shared with the extension host, which calls [`Self::record`] before
/// the request leaves, and with the window, which settles the attempt when the
/// host reports what came of it.
#[derive(Clone, Default)]
pub(crate) struct Journal(std::rc::Rc<std::cell::RefCell<Inner>>);

impl Journal {
    pub(crate) fn set_store(&self, store: Option<PublicationStore>) {
        self.0.borrow_mut().store = store;
    }

    pub(crate) fn store(&self) -> Option<PublicationStore> {
        self.0.borrow().store.clone()
    }

    /// Say which review the next attempt belongs to.
    pub(crate) fn aim(&self, key: ReviewKey) {
        self.0.borrow_mut().aimed = Some(key);
    }

    /// The attempt this process has not heard the end of.
    pub(crate) fn in_flight(&self) -> Option<(String, ReviewKey)> {
        self.0.borrow().in_flight.clone()
    }

    /// Write the attempt down, before its request is made.
    pub(crate) fn record(
        &self,
        attempt: &proofread_extensions::SubmissionAttempt,
    ) -> Result<(), String> {
        let mut inner = self.0.borrow_mut();
        let Some(store) = inner.store.clone() else {
            // A host that keeps no state keeps no records either.
            return Ok(());
        };
        let Some(key) = inner.aimed.clone() else {
            return Err("no review is open to record it against".to_owned());
        };
        inner.sequence += 1;
        let now = crate::coverage::now();
        let id = format!("attempt-{now}-{}-{}", std::process::id(), inner.sequence);
        let prepared = attempt.prepared();
        let record = SubmissionAttempt {
            id: id.clone(),
            state: State::Pending,
            by: By::Forge,
            note: String::new(),
            attempted_at: now,
            settled_at: None,
            provider: attempt.provider().to_owned(),
            provider_title: prepared.provider_title().to_owned(),
            destination: prepared.destination().to_owned(),
            address: attempt.address().to_owned(),
            account: prepared.account().map(str::to_owned),
            review_id: None,
            url: None,
            head: prepared.commit_id().to_owned(),
            base: prepared.base().to_owned(),
            verdict: prepared.verdict(),
            summary: prepared.submission().summary().to_owned(),
            body: prepared.body().to_owned(),
            findings: prepared
                .submission()
                .findings()
                .iter()
                .map(|found| PublishedCopy {
                    finding: found.id().clone(),
                    text: found.text().to_owned(),
                    place: match found.place() {
                        proofread_review::SubmittedPlace::Comparison => Place::Comparison,
                        proofread_review::SubmittedPlace::File { path } => {
                            Place::File { path: path.clone() }
                        }
                        proofread_review::SubmittedPlace::Line {
                            path, side, line, ..
                        } => Place::Line {
                            path: path.clone(),
                            side: *side,
                            line: *line,
                        },
                    },
                })
                .collect(),
        };
        store.update(&key, |records| {
            records.push(record);
            Ok(())
        })?;
        inner.in_flight = Some((id, key));
        Ok(())
    }

    /// Settle the attempt in flight, in the history it was written to, whatever
    /// review is open now. Returns that history's key and what is now in it.
    pub(crate) fn settle(
        &self,
        outcome: Outcome,
    ) -> Option<(ReviewKey, Result<Vec<SubmissionAttempt>, String>)> {
        let mut inner = self.0.borrow_mut();
        let (id, key) = inner.in_flight.take()?;
        let store = inner.store.clone()?;
        let now = crate::coverage::now();
        let result = store
            .update(&key, |records| {
                let record = records
                    .iter_mut()
                    .find(|record| record.id == id)
                    .ok_or_else(|| "the attempt is no longer in the history".to_owned())?;
                match outcome {
                    Outcome::Confirmed { review_id, url, at } => {
                        record.state = State::Confirmed;
                        record.by = By::Forge;
                        record.review_id = review_id;
                        record.url = url;
                        record.settled_at = Some(at);
                    }
                    Outcome::NotSubmitted(why) => {
                        record.state = State::NotSubmitted;
                        record.by = By::Forge;
                        record.note = why;
                        record.settled_at = Some(now);
                    }
                    Outcome::NotConfirmed(why) => {
                        record.state = State::NotConfirmed;
                        record.by = By::Forge;
                        record.note = why;
                        record.settled_at = Some(now);
                    }
                }
                Ok(())
            })
            .map(|((), records)| records);
        Some((key, result))
    }
}

/// What the open review's history says, kept for drawing.
pub(crate) struct Ledger {
    journal: Journal,
    key: Option<ReviewKey>,
    records: Vec<SubmissionAttempt>,
    problem: Option<String>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new(Journal::default())
    }
}

impl Ledger {
    pub(crate) fn new(journal: Journal) -> Self {
        Self {
            journal,
            key: None,
            records: Vec::new(),
            problem: None,
        }
    }

    pub(crate) fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Read the history of `key`, or none when no review is open. An attempt
    /// this process did not send and nothing settled is not confirmed.
    pub(crate) fn follow(&mut self, key: Option<ReviewKey>) {
        self.key = key;
        self.reload();
    }

    pub(crate) fn reload(&mut self) {
        let loaded = match (&self.key, self.journal.store()) {
            (Some(key), Some(store)) => {
                let live = self.journal.in_flight();
                let live = live
                    .as_ref()
                    .filter(|(_, live_key)| live_key == key)
                    .map(|(id, _)| id.as_str());
                store.open(key, live, crate::coverage::now())
            }
            _ => Loaded::default(),
        };
        self.records = loaded.records;
        self.problem = loaded.problem;
    }

    /// Take the records a change to the history of `key` left, when that is the
    /// open review's; a change to another review's changes nothing on screen.
    pub(crate) fn adopt(&mut self, key: &ReviewKey, records: Vec<SubmissionAttempt>) {
        if self.key.as_ref() == Some(key) {
            self.records = records;
            self.problem = None;
        }
    }

    /// Newest first, as the history lists them.
    pub(crate) fn records(&self) -> &[SubmissionAttempt] {
        &self.records
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub(crate) fn standing(&self, finding: &FindingId) -> Standing {
        Standing::of(&self.records, finding)
    }

    /// The attempts nothing has settled, which the reviewer must look at.
    pub(crate) fn uncertain(&self) -> Vec<&SubmissionAttempt> {
        self.records
            .iter()
            .filter(|record| record.is_uncertain())
            .collect()
    }

    /// The reviewer checked the pull request and says what is there.
    pub(crate) fn settle_by_reviewer(
        &mut self,
        id: &str,
        on_forge: bool,
    ) -> Result<Vec<FindingId>, String> {
        let (Some(key), Some(store)) = (self.key.clone(), self.journal.store()) else {
            return Err("There is no history to settle this in.".to_owned());
        };
        let now = crate::coverage::now();
        let (ids, records) = store.update(&key, |records| {
            let record = records
                .iter_mut()
                .find(|record| record.id == id)
                .ok_or_else(|| "That attempt is no longer in the history.".to_owned())?;
            if !record.settle_by_reviewer(on_forge, now) {
                return Err("That attempt is already settled.".to_owned());
            }
            Ok(record
                .findings
                .iter()
                .map(|copy| copy.finding.clone())
                .collect::<Vec<_>>())
        })?;
        self.records = records;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use proofread_review::{ReviewId, ReviewSourceId, Verdict};

    use super::*;

    pub(super) fn record(id: &str, state: State) -> SubmissionAttempt {
        SubmissionAttempt {
            id: id.to_owned(),
            state,
            by: By::Forge,
            note: String::new(),
            attempted_at: 1_700_000_000,
            settled_at: None,
            provider: "github".to_owned(),
            provider_title: "GitHub".to_owned(),
            destination: "octo/proofread#12".to_owned(),
            address: "https://github.com/octo/proofread/pull/12".to_owned(),
            account: Some("reviewer".to_owned()),
            review_id: None,
            url: None,
            head: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766".to_owned(),
            base: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233".to_owned(),
            verdict: Verdict::Approve,
            summary: "Looks good".to_owned(),
            body: "Looks good".to_owned(),
            findings: vec![PublishedCopy {
                finding: FindingId::new("finding-1"),
                text: "as sent".to_owned(),
                place: Place::Line {
                    path: "src/lib.rs".to_owned(),
                    side: Side::Modified,
                    line: 2,
                },
            }],
        }
    }

    fn store(directory: &std::path::Path) -> PublicationStore {
        PublicationStore::new(proofread_review_files::ReviewFiles::in_directory(directory))
    }

    fn key() -> ReviewKey {
        ReviewKey::new(
            ReviewSourceId::new("forge/github"),
            ReviewId::new("octo/proofread#12"),
        )
    }

    #[test]
    fn a_finding_is_sent_edited_since_or_not_confirmed_by_what_the_records_say() {
        let id = FindingId::new("finding-1");
        let private = Standing::of(&[], &id);
        assert!(!private.was_sent() && private.uncertain.is_empty());
        assert_eq!(private.resend_warning(), None);

        let sent = vec![record("a", State::Confirmed)];
        let standing = Standing::of(&sent, &id);
        assert!(standing.was_sent());
        assert!(!standing.edited_since("as sent"));
        assert!(standing.edited_since("changed afterwards"));
        assert!(standing.resend_warning().unwrap().contains("second copy"));

        // An attempt that is not confirmed is not "sent".
        let uncertain = Standing::of(&[record("b", State::NotConfirmed)], &id);
        assert!(!uncertain.was_sent());
        assert!(
            uncertain
                .resend_warning()
                .unwrap()
                .contains("may have reached")
        );

        // A refused attempt is neither.
        let refused = Standing::of(&[record("c", State::NotSubmitted)], &id);
        assert!(!refused.was_sent() && refused.uncertain.is_empty());

        // Sent twice lists both.
        let twice = Standing::of(
            &[record("a", State::Confirmed), record("d", State::Confirmed)],
            &id,
        );
        assert_eq!(twice.sent.len(), 2);
    }

    #[test]
    fn a_record_settled_by_the_reviewer_is_worded_differently_from_the_forges() {
        let mut by_forge = record("a", State::Confirmed);
        by_forge.settled_at = Some(1);
        let mut by_you = by_forge.clone();
        by_you.by = By::Reviewer;
        assert!(state_words(&by_forge).contains("confirmed by GitHub"));
        assert!(state_words(&by_you).contains("recorded by you, not confirmed by GitHub"));
        assert!(state_words(&record("n", State::NotConfirmed)).starts_with("Not confirmed"));
        assert!(state_words(&record("n", State::NotSubmitted)).starts_with("Not submitted"));
    }

    #[test]
    fn an_answer_settles_the_attempt_in_the_history_it_was_written_to_and_no_other() {
        let directory = tempfile::tempdir().unwrap();
        let journal = Journal::default();
        journal.set_store(Some(store(directory.path())));
        let key = key();
        let other = ReviewKey::new(key.source().clone(), ReviewId::new("octo/proofread#13"));
        journal
            .store()
            .unwrap()
            .update(&key, |records| {
                records.push(record("sent", State::Pending));
                Ok(())
            })
            .unwrap();
        journal.0.borrow_mut().in_flight = Some(("sent".to_owned(), key.clone()));

        // The reviewer has moved to another review when the answer comes.
        let mut ledger = Ledger::new(journal.clone());
        ledger.follow(Some(other.clone()));
        let (settled_key, result) = journal
            .settle(Outcome::Confirmed {
                review_id: Some("7".to_owned()),
                url: None,
                at: 9,
            })
            .expect("an attempt was in flight");
        assert_eq!(settled_key, key);
        ledger.adopt(&settled_key, result.unwrap());
        assert!(
            ledger.records().is_empty(),
            "the open review's history is not touched"
        );
        let there = journal.store().unwrap().load(&key).records;
        assert_eq!(there[0].state, State::Confirmed);
        assert_eq!(there[0].review_id.as_deref(), Some("7"));
        assert!(journal.in_flight().is_none(), "settled once");
        assert!(
            journal
                .settle(Outcome::NotSubmitted("late".to_owned()))
                .is_none()
        );
    }
}

#[cfg(test)]
mod path_pin {
    use proofread_review::{ReviewId, ReviewKey, ReviewSourceId};

    use super::*;

    /// The file a review lives in is a promise to earlier builds: a changed
    /// digest or name would orphan what is already on disk. Through
    /// composition: `publications/<digest>.json` beside the workspace file.
    #[test]
    fn a_reviews_file_keeps_the_name_earlier_builds_gave_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = beside(&StateStore::at(dir.path().join("workspace.json")));
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        store
            .update(&key, |records| {
                records.push(super::tests::record("a", State::Pending));
                Ok(())
            })
            .unwrap();
        let names = std::fs::read_dir(dir.path().join("publications"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                dir.path()
                    .join("publications/989beb5857cfc30ecc2f4bef0619dec3.json")
            ]
        );
    }
}
