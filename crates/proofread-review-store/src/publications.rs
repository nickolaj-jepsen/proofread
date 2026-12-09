//! What this device sent to a forge, per review: the file I/O of the
//! publication history.
//!
//! A submission attempt record holds the *published copy*: the exact summary
//! and comments as they were sent, where, against which revisions, as which
//! account, and when. It is written once and never recomputed from a finding.
//!
//! Each review has its own file (`publications/<digest>.json`) beside the
//! drafts, versioned and bounded, replaced atomically. Unlike a draft, an
//! unreadable file is **not** treated as empty: it is kept as it is, reported,
//! and nothing is written over it, because an empty history would let a second
//! copy of something already sent go out unnoticed.
//!
//! How a record reads to the reviewer, and the journal that writes an attempt
//! before its request leaves, stay with the window.

use std::io::Read as _;
use std::path::PathBuf;

use proofread_atomic_file::replace_atomically;
use proofread_comparison::Side;
use proofread_review::{FindingId, ReviewKey, Verdict};
use proofread_review_files::ReviewFiles;
use serde::{Deserialize, Serialize};

/// The only document version this build writes and understands.
const VERSION: u32 = 1;

/// The most bytes one review's publication file may hold, read or written.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// The most records one review keeps. A full history refuses a new attempt
/// instead of dropping an old record: what was sent is never forgotten to make
/// room.
pub const MAX_RECORDS: usize = 100;

/// The longest field kept for an identity, address or message.
const MAX_FIELD: usize = 4096;

/// Where a record stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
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
pub enum By {
    /// The forge's own answer.
    Forge,
    /// The reviewer, after checking.
    Reviewer,
}

/// Where one finding went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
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

/// The published copy of one finding: the private original it is the copy of,
/// and its exact words as the submission sent them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedCopy {
    pub finding: FindingId,
    pub text: String,
    pub place: Place,
}

/// One submission attempt as this device keeps it, and what came of it. It is
/// the durable record of the same attempt the extensions host hands over as
/// `proofread_extensions::SubmissionAttempt` just before the request leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionAttempt {
    pub id: String,
    pub state: State,
    /// Who settled it; meaningful for `Confirmed` and `NotSubmitted`.
    pub by: By,
    /// The forge's message, or why the attempt is not confirmed.
    pub note: String,
    pub attempted_at: u64,
    pub settled_at: Option<u64>,
    pub provider: String,
    pub provider_title: String,
    /// Where it went, in the provider's words.
    pub destination: String,
    /// The pull request's address.
    pub address: String,
    pub account: Option<String>,
    pub review_id: Option<String>,
    pub url: Option<String>,
    pub head: String,
    pub base: String,
    pub verdict: Verdict,
    pub summary: String,
    /// The review's body exactly as it was sent.
    pub body: String,
    pub findings: Vec<PublishedCopy>,
}

impl SubmissionAttempt {
    /// Whether the record says the forge has it, by its answer or by the
    /// reviewer's check.
    pub fn is_sent(&self) -> bool {
        self.state == State::Confirmed
    }

    /// Whether it is not known that the forge received it. An attempt nothing
    /// settled counts: it is the same not knowing.
    pub fn is_uncertain(&self) -> bool {
        matches!(self.state, State::NotConfirmed | State::Pending)
    }

    /// The time the record is dated by: when the forge answered, else when the
    /// attempt was made.
    pub fn at(&self) -> u64 {
        self.settled_at.unwrap_or(self.attempted_at)
    }

    /// The link to read it at: the review's own, else the pull request's.
    pub fn link(&self) -> &str {
        self.url.as_deref().unwrap_or(&self.address)
    }
}

// ---------------------------------------------------------------------------
// The store.

/// Where this device keeps its publication records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationStore {
    files: ReviewFiles,
}

/// What a review's file held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    pub records: Vec<SubmissionAttempt>,
    /// Why the file could not be read, when it exists and could not. It is
    /// left exactly as it is, and nothing is written over it.
    pub problem: Option<String>,
}

impl PublicationStore {
    /// The name of the publications directory, beside the workspace file: the
    /// layout earlier builds wrote.
    pub const DIRECTORY: &str = "publications";

    /// The records kept in `files`. Composition places them in
    /// [`Self::DIRECTORY`] beside the workspace file.
    #[must_use]
    pub fn new(files: ReviewFiles) -> Self {
        Self { files }
    }

    fn file(&self, key: &ReviewKey) -> PathBuf {
        self.files.path(key, "json")
    }

    /// The records a review has, or why the file cannot be trusted.
    pub fn load(&self, key: &ReviewKey) -> Loaded {
        let path = self.file(key);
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
        if document.source != key.source().as_str() || document.review != key.review().as_str() {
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
    pub fn update<T>(
        &self,
        key: &ReviewKey,
        change: impl FnOnce(&mut Vec<SubmissionAttempt>) -> Result<T, String>,
    ) -> Result<(T, Vec<SubmissionAttempt>), String> {
        let loaded = self.load(key);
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
            source: key.source().as_str().to_owned(),
            review: key.review().as_str().to_owned(),
            publications: records.iter().map(Wire::of).collect(),
        };
        let text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
        if text.len() > MAX_BYTES {
            return Err(
                "The publication history of this review is as large as it can be kept.".to_owned(),
            );
        }
        replace_atomically(&self.file(key), text.as_bytes()).map_err(|error| error.to_string())?;
        Ok((result, records))
    }

    /// The records of a review as it is opened. An attempt that is still
    /// pending, and is not the one this process has in flight, was cut off: it
    /// is not confirmed, and that is written down.
    pub fn open(&self, key: &ReviewKey, in_flight: Option<&str>, now: u64) -> Loaded {
        let loaded = self.load(key);
        if loaded.problem.is_some()
            || !loaded.records.iter().any(|record| {
                record.state == State::Pending && Some(record.id.as_str()) != in_flight
            })
        {
            return loaded;
        }
        match self.update(key, |records| {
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
    pub fn cut_off(&mut self, now: u64) {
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
    pub fn settle_by_reviewer(&mut self, on_forge: bool, now: u64) -> bool {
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
                    finding: copy.finding.as_str().to_owned(),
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
                finding: FindingId::new(copy.finding),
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
    use proofread_review::{ReviewId, ReviewSourceId};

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
        PublicationStore::new(ReviewFiles::in_directory(directory))
    }

    fn key() -> ReviewKey {
        ReviewKey::new(
            ReviewSourceId::new("forge/github"),
            ReviewId::new("octo/proofread#12"),
        )
    }

    #[test]
    fn records_round_trip_and_an_absent_file_is_an_empty_history() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let key = key();
        assert_eq!(store.load(&key), Loaded::default());
        let mut confirmed = record("a", State::Confirmed);
        confirmed.review_id = Some("7000".to_owned());
        confirmed.url = Some("https://github.com/x#r".to_owned());
        confirmed.settled_at = Some(1_700_000_005);
        let (_, kept) = store
            .update(&key, |records| {
                records.push(confirmed.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(kept, vec![confirmed.clone()]);
        assert_eq!(store.load(&key).records, vec![confirmed]);
        // Another review has its own history.
        assert_eq!(
            store.load(&ReviewKey::new(
                key.source().clone(),
                ReviewId::new("octo/proofread#13")
            )),
            Loaded::default()
        );
    }

    #[test]
    fn an_unreadable_or_newer_file_is_kept_reported_and_never_written_over() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let key = key();
        let path = store.file(&key);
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
            let loaded = store.load(&key);
            assert!(loaded.problem.is_some(), "{contents}");
            assert!(loaded.records.is_empty());
            let refused = store.update(&key, |records| {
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
        let key = key();
        store
            .update(&key, |records| {
                records.push(record("cut", State::Pending));
                records.push(record("live", State::Pending));
                Ok(())
            })
            .unwrap();
        let loaded = store.open(&key, Some("live"), 1_700_000_100);
        assert_eq!(loaded.records[0].state, State::NotConfirmed);
        assert_eq!(loaded.records[0].settled_at, Some(1_700_000_100));
        assert_eq!(loaded.records[1].state, State::Pending);
        // The change was written down, not just shown.
        assert_eq!(store.load(&key).records[0].state, State::NotConfirmed);
    }

    #[test]
    fn a_full_history_refuses_a_new_attempt_and_drops_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(directory.path());
        let key = key();
        store
            .update(&key, |records| {
                for number in 0..MAX_RECORDS {
                    records.push(record(&format!("r{number}"), State::Confirmed));
                }
                Ok(())
            })
            .unwrap();
        let refused = store.update(&key, |records| {
            records.push(record("one-more", State::Pending));
            Ok(())
        });
        assert!(refused.unwrap_err().contains("as many records as it can"));
        assert_eq!(store.load(&key).records.len(), MAX_RECORDS);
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

    /// What an earlier build wrote, byte for byte, at the name it gave it: a
    /// record with every field set, one finding in each kind of place.
    #[test]
    fn a_file_an_earlier_build_wrote_is_read_field_for_field() {
        let directory = tempfile::tempdir().unwrap();
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        std::fs::create_dir_all(directory.path()).unwrap();
        std::fs::write(
            directory
                .path()
                .join("989beb5857cfc30ecc2f4bef0619dec3.json"),
            r#"{
  "version": 1,
  "source": "git/repo",
  "review": "main..two",
  "publications": [
    {
      "id": "a",
      "state": "confirmed",
      "settled_by": "reviewer",
      "note": "n",
      "attempted_at": 1700000000,
      "settled_at": 1700000005,
      "provider": "github",
      "provider_title": "GitHub",
      "destination": "octo/proofread#12",
      "address": "https://github.com/octo/proofread/pull/12",
      "account": "reviewer",
      "review_id": "7000",
      "url": "https://github.com/x#r",
      "head": "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
      "base": "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
      "verdict": "request-changes",
      "summary": "Looks good",
      "body": "Looks good",
      "findings": [
        {
          "finding": "finding-1",
          "text": "as sent",
          "place": {
            "kind": "line",
            "path": "src/lib.rs",
            "side": "modified",
            "line": 2
          }
        },
        {
          "finding": "finding-2",
          "text": "t2",
          "place": {
            "kind": "line",
            "path": "a.rs",
            "side": "original",
            "line": 9
          }
        },
        {
          "finding": "finding-3",
          "text": "t3",
          "place": {
            "kind": "file",
            "path": "b.rs"
          }
        },
        {
          "finding": "finding-4",
          "text": "t4",
          "place": {
            "kind": "comparison"
          }
        }
      ]
    }
  ]
}
"#,
        )
        .unwrap();
        let loaded = store(directory.path()).load(&key);
        assert_eq!(loaded.problem, None);
        let find = |id: &str, text: &str, place: Place| PublishedCopy {
            finding: FindingId::new(id),
            text: text.to_owned(),
            place,
        };
        assert_eq!(
            loaded.records,
            vec![SubmissionAttempt {
                id: "a".to_owned(),
                state: State::Confirmed,
                by: By::Reviewer,
                note: "n".to_owned(),
                attempted_at: 1_700_000_000,
                settled_at: Some(1_700_000_005),
                provider: "github".to_owned(),
                provider_title: "GitHub".to_owned(),
                destination: "octo/proofread#12".to_owned(),
                address: "https://github.com/octo/proofread/pull/12".to_owned(),
                account: Some("reviewer".to_owned()),
                review_id: Some("7000".to_owned()),
                url: Some("https://github.com/x#r".to_owned()),
                head: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766".to_owned(),
                base: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233".to_owned(),
                verdict: Verdict::RequestChanges,
                summary: "Looks good".to_owned(),
                body: "Looks good".to_owned(),
                findings: vec![
                    find(
                        "finding-1",
                        "as sent",
                        Place::Line {
                            path: "src/lib.rs".to_owned(),
                            side: Side::Modified,
                            line: 2,
                        },
                    ),
                    find(
                        "finding-2",
                        "t2",
                        Place::Line {
                            path: "a.rs".to_owned(),
                            side: Side::Original,
                            line: 9,
                        },
                    ),
                    find(
                        "finding-3",
                        "t3",
                        Place::File {
                            path: "b.rs".to_owned(),
                        },
                    ),
                    find("finding-4", "t4", Place::Comparison),
                ],
            }]
        );
    }
}
