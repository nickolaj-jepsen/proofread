//! What this device sent to a forge, apart from the private originals.
//!
//! A submission attempt record holds the *published copy*: the exact summary
//! and comments as they were sent, where, against which revisions, as which
//! account, and when. It is written once and never recomputed from a finding, so editing or removing the
//! private original leaves it as it was. Nothing here retracts anything on the
//! forge: deleting a finding, or a record, changes only this device.
//!
//! Each review has its own file (`publications/<digest>.json`) beside the
//! drafts, versioned and bounded, replaced atomically. Unlike a draft, an
//! unreadable file is **not** treated as empty: it is kept as it is, reported,
//! and nothing is written over it, because an empty history would let a second
//! copy of something already sent go out unnoticed.
//!
//! An attempt is written *before* its request leaves the application
//! ([`State::Pending`]) and settled when the answer arrives. An attempt found
//! unsettled when a review is opened was cut off (the application ended while
//! the forge held the answer) and is [`State::NotConfirmed`]: it is not known
//! whether the forge received it. Only the reviewer can settle that, after
//! checking the pull request; it is never guessed.

use std::io::Read as _;
use std::path::PathBuf;

use proofread_review::{FindingId, ReviewId, ReviewSourceId, Side, Verdict};
use serde::{Deserialize, Serialize};

use crate::state::{StateStore, replace_atomically};

/// The only document version this build writes and understands.
const VERSION: u32 = 1;

/// The most bytes one review's publication file may hold, read or written.
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;

/// The most records one review keeps. A full history refuses a new attempt
/// instead of dropping an old record: what was sent is never forgotten to make
/// room.
pub(crate) const MAX_RECORDS: usize = 100;

/// The longest field kept for an identity, address or message.
const MAX_FIELD: usize = 4096;

/// Where a record stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// Written before the request left; no answer has settled it yet.
    Pending,
    /// It is on the forge.
    Confirmed,
    /// The forge refused it, or the reviewer found it is not there.
    NotSubmitted,
    /// No answer: it is not known whether the forge received it.
    NotConfirmed,
}

impl State {
    fn token(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::NotSubmitted => "not-submitted",
            Self::NotConfirmed => "not-confirmed",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::Confirmed,
            Self::NotSubmitted,
            Self::NotConfirmed,
        ]
        .into_iter()
        .find(|state| state.token() == token)
    }
}

/// Who settled a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The forge's own answer.
    Forge,
    /// The reviewer, after checking.
    Reviewer,
}

/// Where one finding went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Comparison,
    File {
        path: String,
    },
    Line {
        path: String,
        side: Side,
        line: usize,
    },
}

impl Place {
    /// Where it went, in words.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Comparison => "the whole comparison, in the summary".to_owned(),
            Self::File { path } => format!("file {path}, in the summary"),
            Self::Line { path, side, line } => match side {
                Side::Modified => format!("{path}, line {line}"),
                Side::Original => format!("{path}, line {line}, original side"),
            },
        }
    }
}

/// The published copy of one finding: the private original it is the copy of,
/// and its exact words as the submission sent them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublishedCopy {
    pub(crate) finding: String,
    pub(crate) text: String,
    pub(crate) place: Place,
}

/// One submission attempt as this device keeps it, and what came of it. It is
/// the durable record of the same attempt the extensions host hands over as
/// `proofread_extensions::SubmissionAttempt` just before the request leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubmissionAttempt {
    pub(crate) id: String,
    pub(crate) state: State,
    /// Who settled it; meaningful for `Confirmed` and `NotSubmitted`.
    pub(crate) by: By,
    /// The forge's message, or why the attempt is not confirmed.
    pub(crate) note: String,
    pub(crate) attempted_at: u64,
    pub(crate) settled_at: Option<u64>,
    pub(crate) provider: String,
    pub(crate) provider_title: String,
    /// Where it went, in the provider's words.
    pub(crate) destination: String,
    /// The pull request's address.
    pub(crate) address: String,
    pub(crate) account: Option<String>,
    pub(crate) review_id: Option<String>,
    pub(crate) url: Option<String>,
    pub(crate) head: String,
    pub(crate) base: String,
    pub(crate) verdict: Verdict,
    pub(crate) summary: String,
    /// The review's body exactly as it was sent.
    pub(crate) body: String,
    pub(crate) findings: Vec<PublishedCopy>,
}

impl SubmissionAttempt {
    /// Whether the record says the forge has it, by its answer or by the
    /// reviewer's check.
    pub(crate) fn is_sent(&self) -> bool {
        self.state == State::Confirmed
    }

    /// Whether it is not known that the forge received it. An attempt nothing
    /// settled counts: it is the same not knowing.
    pub(crate) fn is_uncertain(&self) -> bool {
        matches!(self.state, State::NotConfirmed | State::Pending)
    }

    /// The time the record is dated by: when the forge answered, else when the
    /// attempt was made.
    pub(crate) fn at(&self) -> u64 {
        self.settled_at.unwrap_or(self.attempted_at)
    }

    /// The link to read it at: the review's own, else the pull request's.
    pub(crate) fn link(&self) -> &str {
        self.url.as_deref().unwrap_or(&self.address)
    }
}

/// Short form of a revision id.
pub(crate) fn short(revision: &str) -> String {
    revision.chars().take(7).collect()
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
            let Some(copy) = record
                .findings
                .iter()
                .find(|copy| copy.finding == finding.as_str())
            else {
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

    /// The words that say what became of the finding, one line each: every
    /// time it was sent, every attempt that is not confirmed, and, after an
    /// edit, that the published copy is not the current text.
    pub(crate) fn notes(&self, text: &str) -> Vec<String> {
        let mut notes = Vec::new();
        for (record, copy) in &self.sent {
            notes.push(sent_words(record, copy));
        }
        if self.edited_since(text)
            && let Some((record, copy)) = self.sent.last()
        {
            notes.push(format!(
                "Edited since it was sent. The published copy on {} is unchanged and says: {} \
                 Your private original now says something else.",
                record.provider_title,
                copy.text.replace('\n', " ")
            ));
        }
        for record in &self.uncertain {
            notes.push(format!(
                "Not confirmed: an attempt on {} to send it to {} got no answer, so it may be on \
                 {}. Check the pull request: {}",
                crate::coverage::describe_time(record.attempted_at),
                record.provider_title,
                record.provider_title,
                record.address
            ));
        }
        notes
    }

    /// What became of the finding in one run of words: the first thing a row
    /// says about it.
    pub(crate) fn summary(&self, text: &str) -> String {
        let notes = self.notes(text);
        if notes.is_empty() {
            return self.headline();
        }
        let joined = notes.join(" · ");
        if self.sent.len() > 1 {
            format!("{}: {joined}", self.headline())
        } else {
            joined
        }
    }

    /// Where the finding stands, as a phrase after "on this device only".
    pub(crate) fn phrase(&self) -> String {
        if self.sent.is_empty() && self.uncertain.is_empty() {
            return "never sent".to_owned();
        }
        let headline = self.headline();
        let mut letters = headline.chars();
        match letters.next() {
            Some(first) => first.to_lowercase().chain(letters).collect(),
            None => headline,
        }
    }

    /// The first words of the marker: where the finding stands.
    pub(crate) fn headline(&self) -> String {
        if self.sent.is_empty() && self.uncertain.is_empty() {
            return "Private: never sent".to_owned();
        }
        let mut parts = Vec::new();
        if let Some((record, _)) = self.sent.last() {
            parts.push(match self.sent.len() {
                1 => format!("Sent to {}", record.provider_title),
                times => format!("Sent to {} {times} times", record.provider_title),
            });
        }
        if !self.uncertain.is_empty() {
            parts.push("not confirmed whether an attempt reached the forge".to_owned());
        }
        parts.join(" · ")
    }
}

/// One time a finding was sent, in words.
pub(crate) fn sent_words(record: &SubmissionAttempt, copy: &PublishedCopy) -> String {
    let when = crate::coverage::describe_time(record.at());
    let verdict = record.verdict.words();
    let head = short(&record.head);
    let place = copy.place.words();
    let how = match record.by {
        By::Forge => format!("Sent to {} on {when}", record.provider_title),
        By::Reviewer => format!(
            "Sent to {} (recorded by you after you checked; {} did not confirm it to Proofread) \
             on {when}",
            record.provider_title, record.provider_title
        ),
    };
    format!(
        "{how} in a review with the verdict {verdict}, at head {head} ({place}) · {}",
        record.link()
    )
}

/// How a record reads at the top of a history row: a symbol and words, so a
/// state is never colour alone.
pub(crate) fn state_words(record: &SubmissionAttempt) -> String {
    let title = &record.provider_title;
    match (record.state, record.by) {
        (State::Confirmed, By::Forge) => format!("✓ Sent to {title} · confirmed by {title}"),
        (State::Confirmed, By::Reviewer) => {
            format!("✓ Sent to {title} · recorded by you, not confirmed by {title}")
        }
        (State::NotSubmitted, By::Forge) => {
            format!("✗ Not submitted · {title} did not accept it, nothing was published")
        }
        (State::NotSubmitted, By::Reviewer) => {
            format!("✗ Not submitted · you checked: it is not on {title}")
        }
        (State::NotConfirmed | State::Pending, _) => {
            format!("? Not confirmed · it is not known whether {title} received it")
        }
    }
}

// ---------------------------------------------------------------------------
// The store.

/// Where this device keeps its publication records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicationStore {
    directory: PathBuf,
}

/// What a review's file held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loaded {
    pub(crate) records: Vec<SubmissionAttempt>,
    /// Why the file could not be read, when it exists and could not. It is
    /// left exactly as it is, and nothing is written over it.
    pub(crate) problem: Option<String>,
}

impl PublicationStore {
    /// The publications directory that belongs to the state at `state`.
    pub(crate) fn beside(state: &StateStore) -> Self {
        let directory = state.path().parent().map_or_else(
            || PathBuf::from("publications"),
            |parent| parent.join("publications"),
        );
        Self { directory }
    }

    fn file(&self, source: &ReviewSourceId, review: &ReviewId) -> PathBuf {
        let key = format!("{}\u{1f}{}", source.as_str(), review.as_str());
        let high = digest(key.as_bytes(), 0xcbf2_9ce4_8422_2325);
        let low = digest(key.as_bytes(), 0x8422_2325_cbf2_9ce4);
        self.directory.join(format!("{high:016x}{low:016x}.json"))
    }

    /// The records a review has, or why the file cannot be trusted.
    pub(crate) fn load(&self, source: &ReviewSourceId, review: &ReviewId) -> Loaded {
        let path = self.file(source, review);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Loaded::default();
            }
            Err(error) => return Loaded::unreadable(&path, &error.to_string()),
        };
        let mut text = String::new();
        if let Err(error) = file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text) {
            return Loaded::unreadable(&path, &error.to_string());
        }
        if text.len() > MAX_BYTES {
            return Loaded::unreadable(&path, "it is larger than Proofread will read");
        }
        let document: Document = match serde_json::from_str(&text) {
            Ok(document) => document,
            Err(error) => return Loaded::unreadable(&path, &error.to_string()),
        };
        if document.version != VERSION {
            return Loaded::unreadable(
                &path,
                &format!(
                    "it was written by another version of Proofread (format {})",
                    document.version
                ),
            );
        }
        if document.source != source.as_str() || document.review != review.as_str() {
            return Loaded::unreadable(&path, "it belongs to another review");
        }
        let mut records = Vec::new();
        for wire in document.publications {
            match wire.into_record() {
                Ok(record) => records.push(record),
                Err(why) => return Loaded::unreadable(&path, &why),
            }
        }
        if records.len() > MAX_RECORDS {
            return Loaded::unreadable(&path, "it holds more records than Proofread reads");
        }
        Loaded {
            records,
            problem: None,
        }
    }

    /// Change a review's records and keep the result, or say why not.
    ///
    /// The change is applied to what is on disk now, so a record written by
    /// another settle is never lost. A file that cannot be read is never
    /// written over, and a history that would pass its bounds refuses the
    /// change.
    pub(crate) fn update<T>(
        &self,
        source: &ReviewSourceId,
        review: &ReviewId,
        change: impl FnOnce(&mut Vec<SubmissionAttempt>) -> Result<T, String>,
    ) -> Result<(T, Vec<SubmissionAttempt>), String> {
        let loaded = self.load(source, review);
        if let Some(problem) = loaded.problem {
            return Err(problem);
        }
        let mut records = loaded.records;
        let result = change(&mut records)?;
        if records.len() > MAX_RECORDS {
            return Err(format!(
                "The publication history of this review holds as many records as it can \
                 ({MAX_RECORDS}); none is ever dropped to make room."
            ));
        }
        let document = Document {
            version: VERSION,
            source: source.as_str().to_owned(),
            review: review.as_str().to_owned(),
            publications: records.iter().map(Wire::of).collect(),
        };
        let text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
        if text.len() > MAX_BYTES {
            return Err(
                "The publication history of this review is as large as it can be kept.".to_owned(),
            );
        }
        replace_atomically(&self.file(source, review), text.as_bytes())
            .map_err(|error| error.to_string())?;
        Ok((result, records))
    }

    /// The records of a review as it is opened. An attempt that is still
    /// pending, and is not the one this process has in flight, was cut off: it
    /// is not confirmed, and that is written down.
    pub(crate) fn open(
        &self,
        source: &ReviewSourceId,
        review: &ReviewId,
        in_flight: Option<&str>,
        now: u64,
    ) -> Loaded {
        let loaded = self.load(source, review);
        if loaded.problem.is_some()
            || !loaded.records.iter().any(|record| {
                record.state == State::Pending && Some(record.id.as_str()) != in_flight
            })
        {
            return loaded;
        }
        match self.update(source, review, |records| {
            for record in records.iter_mut() {
                if record.state == State::Pending && Some(record.id.as_str()) != in_flight {
                    record.cut_off(now);
                }
            }
            Ok(())
        }) {
            Ok(((), records)) => Loaded {
                records,
                problem: None,
            },
            // Not written: it still reads as not confirmed.
            Err(_) => Loaded {
                records: {
                    let mut records = loaded.records;
                    for record in &mut records {
                        if record.state == State::Pending && Some(record.id.as_str()) != in_flight {
                            record.cut_off(now);
                        }
                    }
                    records
                },
                problem: None,
            },
        }
    }
}

impl Loaded {
    fn unreadable(path: &std::path::Path, why: &str) -> Self {
        Self {
            records: Vec::new(),
            problem: Some(format!(
                "The publication history of this review ({}) cannot be read: {why}. It is kept \
                 exactly as it is and Proofread writes nothing over it; until it is moved or \
                 repaired, nothing more can be recorded, so nothing is submitted from here.",
                path.display()
            )),
        }
    }
}

impl SubmissionAttempt {
    /// The attempt was cut off: no answer was ever read.
    pub(crate) fn cut_off(&mut self, now: u64) {
        self.state = State::NotConfirmed;
        self.by = By::Forge;
        self.note = "Proofread was closed before the answer arrived, so it is not known whether \
                     it received the review."
            .to_owned();
        self.settled_at = Some(now);
    }

    /// The reviewer checked the pull request and says what is there.
    ///
    /// Only a record that is not confirmed can be settled this way; anything
    /// else is left alone.
    pub(crate) fn settle_by_reviewer(&mut self, on_forge: bool, now: u64) -> bool {
        if !self.is_uncertain() {
            return false;
        }
        self.state = if on_forge {
            State::Confirmed
        } else {
            State::NotSubmitted
        };
        self.by = By::Reviewer;
        self.note = if on_forge {
            "You checked the pull request and recorded that it is there.".to_owned()
        } else {
            "You checked the pull request and recorded that it is not there.".to_owned()
        };
        self.settled_at = Some(now);
        true
    }
}

// ---------------------------------------------------------------------------
// The journal: the one place attempts are written and settled.

/// A review's identity in the stores.
pub(crate) type Key = (ReviewSourceId, ReviewId);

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
    aimed: Option<Key>,
    /// The attempt this process has sent and not yet settled, and whose
    /// history it belongs to. An answer settles this one and no other.
    in_flight: Option<(String, Key)>,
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
    pub(crate) fn aim(&self, key: Key) {
        self.0.borrow_mut().aimed = Some(key);
    }

    /// The attempt this process has not heard the end of.
    pub(crate) fn in_flight(&self) -> Option<(String, Key)> {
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
        let Some((source, review)) = inner.aimed.clone() else {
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
                    finding: found.id().as_str().to_owned(),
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
        store.update(&source, &review, |records| {
            records.push(record);
            Ok(())
        })?;
        inner.in_flight = Some((id, (source, review)));
        Ok(())
    }

    /// Settle the attempt in flight, in the history it was written to, whatever
    /// review is open now. Returns that history's key and what is now in it.
    pub(crate) fn settle(
        &self,
        outcome: Outcome,
    ) -> Option<(Key, Result<Vec<SubmissionAttempt>, String>)> {
        let mut inner = self.0.borrow_mut();
        let (id, key) = inner.in_flight.take()?;
        let store = inner.store.clone()?;
        let now = crate::coverage::now();
        let result = store
            .update(&key.0, &key.1, |records| {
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
    key: Option<Key>,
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
    pub(crate) fn follow(&mut self, key: Option<Key>) {
        self.key = key;
        self.reload();
    }

    pub(crate) fn reload(&mut self) {
        let loaded = match (&self.key, self.journal.store()) {
            (Some((source, review)), Some(store)) => {
                let live = self.journal.in_flight();
                let live = live
                    .as_ref()
                    .filter(|(_, key)| key == &(source.clone(), review.clone()))
                    .map(|(id, _)| id.as_str());
                store.open(source, review, live, crate::coverage::now())
            }
            _ => Loaded::default(),
        };
        self.records = loaded.records;
        self.problem = loaded.problem;
    }

    /// Take the records a change to the history of `key` left, when that is the
    /// open review's; a change to another review's changes nothing on screen.
    pub(crate) fn adopt(&mut self, key: &Key, records: Vec<SubmissionAttempt>) {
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
        let (Some((source, review)), Some(store)) = (self.key.clone(), self.journal.store()) else {
            return Err("There is no history to settle this in.".to_owned());
        };
        let now = crate::coverage::now();
        let (ids, records) = store.update(&source, &review, |records| {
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
                .map(|copy| FindingId::new(copy.finding.clone()))
                .collect::<Vec<_>>())
        })?;
        self.records = records;
        Ok(ids)
    }
}

/// FNV-1a over `bytes` from `seed`.
fn digest(bytes: &[u8], seed: u64) -> u64 {
    bytes.iter().fold(seed, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

// ---------------------------------------------------------------------------
// The wire shape: private; `SubmissionAttempt` is the model.

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    source: String,
    review: String,
    publications: Vec<Wire>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    id: String,
    state: String,
    settled_by: String,
    #[serde(default)]
    note: String,
    attempted_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settled_at: Option<u64>,
    provider: String,
    provider_title: String,
    destination: String,
    address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    head: String,
    base: String,
    verdict: String,
    summary: String,
    body: String,
    findings: Vec<WireCopy>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WireCopy {
    finding: String,
    text: String,
    place: WirePlace,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum WirePlace {
    Comparison,
    File {
        path: String,
    },
    Line {
        path: String,
        side: String,
        line: usize,
    },
}

impl Wire {
    fn of(record: &SubmissionAttempt) -> Self {
        Self {
            id: record.id.clone(),
            state: record.state.token().to_owned(),
            settled_by: match record.by {
                By::Forge => "forge",
                By::Reviewer => "reviewer",
            }
            .to_owned(),
            note: record.note.clone(),
            attempted_at: record.attempted_at,
            settled_at: record.settled_at,
            provider: record.provider.clone(),
            provider_title: record.provider_title.clone(),
            destination: record.destination.clone(),
            address: record.address.clone(),
            account: record.account.clone(),
            review_id: record.review_id.clone(),
            url: record.url.clone(),
            head: record.head.clone(),
            base: record.base.clone(),
            verdict: record.verdict.token().to_owned(),
            summary: record.summary.clone(),
            body: record.body.clone(),
            findings: record
                .findings
                .iter()
                .map(|copy| WireCopy {
                    finding: copy.finding.clone(),
                    text: copy.text.clone(),
                    place: match &copy.place {
                        Place::Comparison => WirePlace::Comparison,
                        Place::File { path } => WirePlace::File { path: path.clone() },
                        Place::Line { path, side, line } => WirePlace::Line {
                            path: path.clone(),
                            side: match side {
                                Side::Original => "original",
                                _ => "modified",
                            }
                            .to_owned(),
                            line: *line,
                        },
                    },
                })
                .collect(),
        }
    }

    fn into_record(self) -> Result<SubmissionAttempt, String> {
        let bounded = |value: &str| value.chars().count() <= MAX_FIELD;
        if self.id.is_empty()
            || ![
                &self.id,
                &self.provider,
                &self.provider_title,
                &self.destination,
                &self.address,
                &self.head,
                &self.base,
            ]
            .into_iter()
            .all(|value| bounded(value))
        {
            return Err("a record has an identity or address that is not usable".to_owned());
        }
        let state = State::from_token(&self.state)
            .ok_or_else(|| format!("a record has the unknown state {:?}", self.state))?;
        let by = match self.settled_by.as_str() {
            "forge" => By::Forge,
            "reviewer" => By::Reviewer,
            other => return Err(format!("a record was settled by an unknown {other:?}")),
        };
        let verdict = Verdict::from_token(&self.verdict)
            .ok_or_else(|| format!("a record has the unknown verdict {:?}", self.verdict))?;
        let mut findings = Vec::new();
        for copy in self.findings {
            let place = match copy.place {
                WirePlace::Comparison => Place::Comparison,
                WirePlace::File { path } => Place::File { path },
                WirePlace::Line { path, side, line } => Place::Line {
                    path,
                    side: match side.as_str() {
                        "original" => Side::Original,
                        "modified" => Side::Modified,
                        other => return Err(format!("a record has the unknown side {other:?}")),
                    },
                    line,
                },
            };
            findings.push(PublishedCopy {
                finding: copy.finding,
                text: copy.text,
                place,
            });
        }
        Ok(SubmissionAttempt {
            id: self.id,
            state,
            by,
            note: self.note,
            attempted_at: self.attempted_at,
            settled_at: self.settled_at,
            provider: self.provider,
            provider_title: self.provider_title,
            destination: self.destination,
            address: self.address,
            account: self.account,
            review_id: self.review_id,
            url: self.url,
            head: self.head,
            base: self.base,
            verdict,
            summary: self.summary,
            body: self.body,
            findings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, state: State) -> SubmissionAttempt {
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
                finding: "finding-1".to_owned(),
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
        PublicationStore {
            directory: directory.to_path_buf(),
        }
    }

    fn key() -> (ReviewSourceId, ReviewId) {
        (
            ReviewSourceId::new("forge/github"),
            ReviewId::new("octo/proofread#12"),
        )
    }

    #[test]
    fn records_round_trip_and_an_absent_file_is_an_empty_history() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let (source, review) = key();
        assert_eq!(store.load(&source, &review), Loaded::default());
        let mut confirmed = record("a", State::Confirmed);
        confirmed.review_id = Some("7000".to_owned());
        confirmed.url = Some("https://github.com/x#r".to_owned());
        confirmed.settled_at = Some(1_700_000_005);
        let (_, kept) = store
            .update(&source, &review, |records| {
                records.push(confirmed.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(kept, vec![confirmed.clone()]);
        assert_eq!(store.load(&source, &review).records, vec![confirmed]);
        // Another review has its own history.
        assert_eq!(
            store.load(&source, &ReviewId::new("octo/proofread#13")),
            Loaded::default()
        );
    }

    #[test]
    fn an_unreadable_or_newer_file_is_kept_reported_and_never_written_over() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let (source, review) = key();
        let path = store.file(&source, &review);
        for contents in [
            "not json".to_owned(),
            r#"{"version":2,"source":"forge/github","review":"octo/proofread#12","publications":[]}"#
                .to_owned(),
            r#"{"version":1,"source":"other","review":"octo/proofread#12","publications":[]}"#
                .to_owned(),
            r#"{"version":1,"source":"forge/github","review":"octo/proofread#12","publications":[{"id":"a"}]}"#
                .to_owned(),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &contents).unwrap();
            let loaded = store.load(&source, &review);
            assert!(loaded.problem.is_some(), "{contents}");
            assert!(loaded.records.is_empty());
            let refused = store.update(&source, &review, |records| {
                records.push(record("b", State::Pending));
                Ok(())
            });
            assert!(refused.is_err(), "{contents}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn a_pending_attempt_found_when_a_review_opens_is_not_confirmed_unless_it_is_in_flight() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let (source, review) = key();
        store
            .update(&source, &review, |records| {
                records.push(record("cut", State::Pending));
                records.push(record("live", State::Pending));
                Ok(())
            })
            .unwrap();
        let loaded = store.open(&source, &review, Some("live"), 1_700_000_100);
        assert_eq!(loaded.records[0].state, State::NotConfirmed);
        assert_eq!(loaded.records[0].settled_at, Some(1_700_000_100));
        assert_eq!(loaded.records[1].state, State::Pending);
        // The change was written down, not just shown.
        assert_eq!(
            store.load(&source, &review).records[0].state,
            State::NotConfirmed
        );
    }

    #[test]
    fn a_full_history_refuses_a_new_attempt_and_drops_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let (source, review) = key();
        store
            .update(&source, &review, |records| {
                for number in 0..MAX_RECORDS {
                    records.push(record(&format!("r{number}"), State::Confirmed));
                }
                Ok(())
            })
            .unwrap();
        let refused = store.update(&source, &review, |records| {
            records.push(record("one-more", State::Pending));
            Ok(())
        });
        assert!(refused.unwrap_err().contains("as many records as it can"));
        assert_eq!(store.load(&source, &review).records.len(), MAX_RECORDS);
    }

    #[test]
    fn only_a_record_that_is_not_confirmed_can_be_settled_by_the_reviewer() {
        let mut uncertain = record("a", State::NotConfirmed);
        assert!(uncertain.settle_by_reviewer(true, 5));
        assert_eq!(
            (uncertain.state, uncertain.by),
            (State::Confirmed, By::Reviewer)
        );
        assert!(!uncertain.settle_by_reviewer(false, 6), "settled once");
        let mut elsewhere = record("b", State::NotConfirmed);
        assert!(elsewhere.settle_by_reviewer(false, 5));
        assert_eq!(elsewhere.state, State::NotSubmitted);
        let mut refused = record("c", State::NotSubmitted);
        assert!(!refused.settle_by_reviewer(true, 5));
        assert_eq!(refused.state, State::NotSubmitted);
    }

    #[test]
    fn a_finding_is_sent_edited_since_or_not_confirmed_by_what_the_records_say() {
        let id = FindingId::new("finding-1");
        let private = Standing::of(&[], &id);
        assert!(!private.was_sent() && private.uncertain.is_empty());
        assert_eq!(private.headline(), "Private: never sent");
        assert_eq!(private.resend_warning(), None);

        let sent = vec![record("a", State::Confirmed)];
        let standing = Standing::of(&sent, &id);
        assert!(standing.was_sent());
        assert!(!standing.edited_since("as sent"));
        assert!(standing.edited_since("changed afterwards"));
        let notes = standing.notes("changed afterwards");
        assert!(notes[0].starts_with("Sent to GitHub on "), "{notes:?}");
        assert!(notes[0].contains("verdict Approve"));
        assert!(notes[0].contains("at head 9f8e7d6 (src/lib.rs, line 2)"));
        assert!(notes[1].starts_with("Edited since it was sent"));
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
        assert!(uncertain.notes("x")[0].starts_with("Not confirmed"));

        // A refused attempt is neither.
        let refused = Standing::of(&[record("c", State::NotSubmitted)], &id);
        assert!(!refused.was_sent() && refused.uncertain.is_empty());

        // Sent twice lists both.
        let twice = Standing::of(
            &[record("a", State::Confirmed), record("d", State::Confirmed)],
            &id,
        );
        assert_eq!(twice.notes("as sent").len(), 2);
        assert_eq!(twice.headline(), "Sent to GitHub 2 times");
    }

    #[test]
    fn a_record_settled_by_the_reviewer_is_worded_differently_from_the_forges() {
        let mut by_forge = record("a", State::Confirmed);
        by_forge.settled_at = Some(1);
        let mut by_you = by_forge.clone();
        by_you.by = By::Reviewer;
        assert!(state_words(&by_forge).contains("confirmed by GitHub"));
        assert!(state_words(&by_you).contains("recorded by you, not confirmed by GitHub"));
        let copy = by_you.findings[0].clone();
        assert!(sent_words(&by_you, &copy).contains("recorded by you after you checked"));
        assert!(state_words(&record("n", State::NotConfirmed)).starts_with("? Not confirmed"));
        assert!(state_words(&record("n", State::NotSubmitted)).starts_with("✗ Not submitted"));
    }

    #[test]
    fn an_answer_settles_the_attempt_in_the_history_it_was_written_to_and_no_other() {
        let directory = tempfile::tempdir().unwrap();
        let journal = Journal::default();
        journal.set_store(Some(store(directory.path())));
        let (source, review) = key();
        let other = (source.clone(), ReviewId::new("octo/proofread#13"));
        journal
            .store()
            .unwrap()
            .update(&source, &review, |records| {
                records.push(record("sent", State::Pending));
                Ok(())
            })
            .unwrap();
        journal.0.borrow_mut().in_flight =
            Some(("sent".to_owned(), (source.clone(), review.clone())));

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
        assert_eq!(settled_key, (source.clone(), review.clone()));
        ledger.adopt(&settled_key, result.unwrap());
        assert!(
            ledger.records().is_empty(),
            "the open review's history is not touched"
        );
        let there = journal.store().unwrap().load(&source, &review).records;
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
    use std::path::PathBuf;

    use proofread_review::{ReviewId, ReviewSourceId};

    use super::*;

    /// The file a review lives in is a promise to earlier builds: a changed
    /// digest or name would orphan what is already on disk.
    #[test]
    fn a_reviews_file_keeps_the_name_earlier_builds_gave_it() {
        let store = PublicationStore::beside(&StateStore::at("/state/workspace.json"));
        let source = ReviewSourceId::new("git/repo");
        let review = ReviewId::new("main..two");
        assert_eq!(
            store.file(&source, &review),
            PathBuf::from("/state/publications/989beb5857cfc30ecc2f4bef0619dec3.json")
        );
    }
}
