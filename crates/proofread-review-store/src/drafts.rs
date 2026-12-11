//! Private review drafts on this device.
//!
//! A draft is one reviewer's collection of findings about one review, and it
//! is local: nothing here sends it anywhere. This owner keeps it durable so an
//! interrupted session does not lose what the reviewer wrote. It sits beside
//! the workspace state in the application's own state directory
//! (`drafts/<review>.json`), never inside a repository, and holds one file per
//! review so drafts of separate reviews are distinct by construction and one
//! review's trouble cannot cost another's findings.
//!
//! Each file is replaced atomically. A finding reaches disk before the paused
//! words it replaces are cleared. A draft larger than this owner will read back
//! is refused rather than written. Reading is tolerant: a missing, unreadable,
//! oversized, malformed, newer-versioned or mismatched file means "nothing
//! saved yet", never a failed start, and a single finding that cannot be
//! restored does not take the others with it. The draft file keeps exactly the
//! keys an earlier build reads (it refuses a file with a key it does not know,
//! and then replaces it), so what the reviewer chose about the draft (what was
//! left out, the verdict, words kept for a composer) lives in a file of its own
//! beside it, `<digest>.choices.json`. Which review is open, and where
//! the reviewer was reading, is not stored here: that belongs to restoring the
//! workspace, which finds its draft through the same review identity.

use std::collections::BTreeMap;
use std::path::PathBuf;

use proofread_comparison::Side;
use proofread_review::{
    Carried, CarriedPlace, ComparisonContext, ComparisonId, ComposerPlace, Destination,
    FileContext, FileId, Finding, FindingId, FindingOrigin, FindingTarget, LineContext,
    MAX_KEY_CHARS, ReviewDraft, ReviewKey, RunEffect, RunOutcome, RunRecord, RunUndone, SnapshotId,
    UnmatchedReason,
};
use serde::{Deserialize, Serialize};

use crate::MAX_FIELD;
use proofread_atomic_file::{read_bounded, replace_atomically};
use proofread_review_files::ReviewFiles;

/// The only document version this build writes and understands.
const DRAFT_VERSION: u32 = 1;

/// The most bytes one draft file may hold, read or written.
const MAX_DRAFT_BYTES: usize = 8 * 1024 * 1024;

/// Where this device keeps its private review drafts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftStore {
    files: ReviewFiles,
}

impl DraftStore {
    /// The name of the drafts directory, beside the workspace file: the
    /// layout earlier builds wrote, so composition and the review index find
    /// the same files.
    pub const DIRECTORY: &str = "drafts";

    /// The drafts kept in `files`. Composition places them in
    /// [`Self::DIRECTORY`] beside the workspace file, so one state directory
    /// holds both and a host that supplies no state keeps no drafts either.
    pub fn new(files: ReviewFiles) -> Self {
        Self { files }
    }

    /// The file a review's draft lives in.
    fn file(&self, key: &ReviewKey) -> PathBuf {
        self.files.path(key, "json")
    }

    /// The draft saved for a review, or an empty one.
    pub fn load(&self, key: &ReviewKey) -> ReviewDraft {
        self.read(key)
            .unwrap_or_else(|| ReviewDraft::new(key.source().clone(), key.review().clone()))
    }

    fn read_document(&self, key: &ReviewKey) -> Option<Document> {
        // Bound the read before allocating: a file that grew past the cap is
        // refused even if it looked small a moment ago.
        let text = read_bounded(&self.file(key), MAX_DRAFT_BYTES)?;
        let document: Document = serde_json::from_str(&text).ok()?;
        if document.version != DRAFT_VERSION
            || document.source != key.source().as_str()
            || document.review != key.review().as_str()
        {
            return None;
        }
        Some(document)
    }

    fn read(&self, key: &ReviewKey) -> Option<ReviewDraft> {
        let mut document = self.read_document(key)?;
        let choices = self
            .read_choices(key)
            .unwrap_or_else(|| document.take_inline_choices());
        let mut next = document.next;
        let mut findings: Vec<Finding> = Vec::new();
        let mut carried: Vec<(FindingId, Carried)> = Vec::new();
        for value in document.findings {
            let Some(field) = serde_json::from_value::<FindingField>(value).ok() else {
                continue;
            };
            // Where an update carried the finding is optional: a finding with
            // a placement this build cannot read is still kept, as written.
            let placement = field
                .carried
                .clone()
                .and_then(|value| serde_json::from_value::<CarriedField>(value).ok())
                .and_then(|field| field.to_carried());
            let Some(finding) = field.into_finding() else {
                continue;
            };
            if findings.iter().any(|kept| kept.id() == finding.id()) {
                continue;
            }
            if let Some(number) = finding
                .id()
                .as_str()
                .strip_prefix("finding-")
                .and_then(|number| number.parse::<u64>().ok())
            {
                next = next.max(number.saturating_add(1));
            }
            if let Some(placement) = placement {
                carried.push((finding.id().clone(), placement));
            }
            findings.push(finding);
        }
        let mut draft =
            ReviewDraft::restore(key.source().clone(), key.review().clone(), next, findings);
        for (id, placement) in carried {
            let _ = draft.restore_carried(&id, placement);
        }
        // What was left out of a destination, and the summary being written for
        // it. A destination this build does not know is skipped; a finding that
        // is gone is not left out. The `selections` of the earlier format are
        // read and dropped: what was chosen then is not what is left out now.
        draft.restore_contributions(
            document
                .contributed
                .into_iter()
                .filter(|[plugin, key]| bounded_field(plugin) && bounded_field(key))
                .map(|[plugin, key]| (plugin, key)),
        );
        draft.restore_runs(
            document.next_run,
            document
                .runs
                .into_iter()
                .filter_map(|value| serde_json::from_value::<RunField>(value).ok())
                .filter_map(RunField::into_record)
                .collect(),
        );
        draft.restore_handed_off(
            choices
                .handed_off
                .into_iter()
                .map(|(id, at)| (FindingId::new(id), at)),
        );
        draft.restore_unsaved(
            choices
                .unsaved
                .into_iter()
                .filter_map(|value| serde_json::from_value::<UnsavedField>(value).ok())
                .filter_map(UnsavedField::into_entry),
        );
        draft.restore_submission(
            choices.left_out.into_iter().filter_map(|(token, ids)| {
                Some((
                    Destination::from_token(&token)?,
                    ids.into_iter().map(FindingId::new).collect(),
                ))
            }),
            document
                .summaries
                .into_iter()
                .filter_map(|(token, text)| Some((Destination::from_token(&token)?, text))),
        );
        draft.set_verdict(
            choices
                .verdict
                .as_deref()
                .and_then(proofread_review::Verdict::from_token),
        );
        Some(draft)
    }

    /// Replace the saved draft of its review.
    ///
    /// The files are individually atomic, not a transaction. If saving stops
    /// between them, the new finding is durable but old choices (including
    /// paused words) can still appear. Retrying the same draft is safe.
    pub fn save(&self, draft: &ReviewDraft) -> std::io::Result<()> {
        let text =
            serde_json::to_string_pretty(&Document::of(draft)).map_err(std::io::Error::other)?;
        if text.len() > MAX_DRAFT_BYTES {
            return Err(std::io::Error::other(
                "the draft exceeded its own read bound",
            ));
        }
        let key = draft.key();
        let choices = Choices::of(draft).encode()?;
        // If choices must survive rewriting an old combined document, first
        // give its inline choices a file of their own. When no choices remain,
        // replacing that legacy file already commits both changes together.
        if choices.is_some()
            && self.read_choices(&key).is_none()
            && let Some(mut old) = self.read_document(&key)
            && let Some(bytes) = old.take_inline_choices().encode()?
        {
            replace_atomically(&self.choices_file(&key), &bytes)?;
        }
        replace_atomically(&self.file(&key), text.as_bytes())?;
        self.write_choices(&key, choices.as_deref())
    }

    /// The file a review's choices live in, beside its draft.
    fn choices_file(&self, key: &ReviewKey) -> PathBuf {
        self.file(key).with_extension("choices.json")
    }

    fn read_choices(&self, key: &ReviewKey) -> Option<Choices> {
        let text = read_bounded(&self.choices_file(key), MAX_DRAFT_BYTES)?;
        let choices: Choices = serde_json::from_str(&text).ok()?;
        (choices.source == key.source().as_str() && choices.review == key.review().as_str())
            .then_some(choices)
    }

    fn write_choices(&self, key: &ReviewKey, bytes: Option<&[u8]>) -> std::io::Result<()> {
        let file = self.choices_file(key);
        if let Some(bytes) = bytes {
            return replace_atomically(&file, bytes);
        }
        match std::fs::remove_file(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// What the reviewer chose about a draft, kept in a file of its own beside it.
///
/// The draft file is read by earlier builds with unknown keys refused, and a
/// file they refuse they treat as empty and replace. So nothing this build
/// adds goes into it: these keys live here, where an earlier build never looks,
/// and this reader ignores keys it does not know.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Choices {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    source: String,
    #[serde(default)]
    review: String,
    /// The findings left out of each destination, by destination token.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    left_out: BTreeMap<String, Vec<String>>,
    /// When each finding was last handed off (seconds since the epoch), by
    /// finding id. Absent until a handoff is copied.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    handed_off: BTreeMap<String, u64>,
    /// The verdict chosen for the forge's review, by token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verdict: Option<String>,
    /// Words written in a composer and not saved as a finding, by place. Parsed
    /// one by one, like the findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unsaved: Vec<serde_json::Value>,
}

impl Choices {
    /// Check the size before publishing the main document.
    fn encode(&self) -> std::io::Result<Option<Vec<u8>>> {
        if self.is_empty() {
            return Ok(None);
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        if bytes.len() > MAX_DRAFT_BYTES {
            return Err(std::io::Error::other(
                "the choices exceeded their own read bound",
            ));
        }
        Ok(Some(bytes))
    }

    fn of(draft: &ReviewDraft) -> Self {
        Self {
            version: 1,
            source: draft.source().as_str().to_owned(),
            review: draft.review().as_str().to_owned(),
            left_out: draft
                .saved_left_out()
                .map(|(destination, chosen)| {
                    (
                        destination.token().to_owned(),
                        chosen.iter().map(|id| id.as_str().to_owned()).collect(),
                    )
                })
                .collect(),
            handed_off: draft
                .saved_handed_off()
                .map(|(id, at)| (id.as_str().to_owned(), at))
                .collect(),
            verdict: draft.verdict().map(|verdict| verdict.token().to_owned()),
            unsaved: draft
                .unsaved_places()
                .filter_map(|(place, text)| {
                    serde_json::to_value(UnsavedField::of(place, text)).ok()
                })
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.left_out.is_empty()
            && self.handed_off.is_empty()
            && self.verdict.is_none()
            && self.unsaved.is_empty()
    }
}

/// The most characters one unsent reply may hold.
pub const MAX_REPLY_CHARS: usize = 20_000;

/// The most unsent replies one review keeps.
const MAX_REPLIES: usize = 200;

impl DraftStore {
    /// The file a review's unsent replies live in, beside its draft.
    ///
    /// A reply to someone else's thread is the reviewer's private text until
    /// they confirm posting it, so it is kept with the draft; it is a sibling
    /// file so the findings' own document, and every draft already on disk,
    /// stays exactly as it was.
    fn replies_file(&self, key: &ReviewKey) -> PathBuf {
        self.files.path(key, "json").with_extension("replies.json")
    }

    /// The replies saved for a review, by thread identity: the unsent text and
    /// the attempts to send that were never confirmed.
    pub fn load_replies(&self, key: &ReviewKey) -> SavedReplies {
        let read = || -> Option<RepliesDocument> {
            let text = read_bounded(&self.replies_file(key), MAX_DRAFT_BYTES)?;
            let document: RepliesDocument = serde_json::from_str(&text).ok()?;
            ((OLDEST_REPLIES_VERSION..=REPLIES_VERSION).contains(&document.version)
                && document.source == key.source().as_str()
                && document.review == key.review().as_str())
            .then_some(document)
        };
        let Some(document) = read() else {
            return SavedReplies::default();
        };
        let kept = |thread: &String| !thread.is_empty() && thread.len() <= MAX_FIELD;
        SavedReplies {
            texts: document
                .replies
                .into_iter()
                .filter(|(thread, text)| {
                    kept(thread)
                        && !text.trim().is_empty()
                        && text.chars().count() <= MAX_REPLY_CHARS
                })
                .take(MAX_REPLIES)
                .collect(),
            attempts: document
                .unconfirmed
                .into_iter()
                .filter(|(thread, attempt)| {
                    kept(thread)
                        && !attempt.text.trim().is_empty()
                        && attempt.text.chars().count() <= MAX_REPLY_CHARS
                })
                .take(MAX_REPLIES)
                .collect(),
        }
    }

    /// Replace the replies saved for a review. Having none removes the file.
    pub fn save_replies(&self, key: &ReviewKey, saved: &SavedReplies) -> std::io::Result<()> {
        let file = self.replies_file(key);
        if saved.texts.is_empty() && saved.attempts.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let text = serde_json::to_string_pretty(&RepliesDocument {
            // Only a document that carries an attempt needs the newer version,
            // so every other replies file stays exactly as an older build wrote
            // and reads it.
            version: if saved.attempts.is_empty() {
                OLDEST_REPLIES_VERSION
            } else {
                REPLIES_VERSION
            },
            source: key.source().as_str().to_owned(),
            review: key.review().as_str().to_owned(),
            replies: saved.texts.clone(),
            unconfirmed: saved.attempts.clone(),
        })
        .map_err(std::io::Error::other)?;
        if text.len() > MAX_DRAFT_BYTES {
            return Err(std::io::Error::other(
                "the replies exceeded their read bound",
            ));
        }
        replace_atomically(&file, text.as_bytes())
    }
}

/// What this device keeps about the replies to one review's threads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedReplies {
    /// The private text of each unsent reply, by thread.
    pub texts: BTreeMap<String, String>,
    /// The threads where a send was attempted and never confirmed.
    pub attempts: BTreeMap<String, ReplyAttempt>,
}

/// A reply the reviewer confirmed sending whose outcome was never learned: it
/// may be on the forge. Kept with the reply's text so it survives a restart.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyAttempt {
    /// When the send was started, in seconds since the Unix epoch.
    pub at: u64,
    /// The account it was sent as, when the provider said which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Exactly the text that was sent.
    pub text: String,
}

/// The oldest replies-document version, which has no attempts.
const OLDEST_REPLIES_VERSION: u32 = 1;

/// The replies-document version that may carry attempts that were never
/// confirmed. A build that predates it refuses such a file as newer than it
/// understands, rather than reading around a field it does not know.
const REPLIES_VERSION: u32 = 2;

/// The on-disk shape of a review's unsent replies.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RepliesDocument {
    version: u32,
    source: String,
    review: String,
    replies: BTreeMap<String, String>,
    /// Absent unless a send was attempted and not confirmed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unconfirmed: BTreeMap<String, ReplyAttempt>,
}

/// The on-disk shape: a private wire format; `ReviewDraft` is the model.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    source: String,
    review: String,
    next: u64,
    /// Parsed one by one, so one bad finding is dropped alone.
    findings: Vec<serde_json::Value>,
    /// The findings left out of each destination, by destination token. Absent
    /// until the reviewer leaves one out.
    ///
    /// Read from a draft written while these keys were kept here; they are
    /// written to the draft's choices file now, never to this document.
    #[serde(default, skip_serializing)]
    left_out: BTreeMap<String, Vec<String>>,
    /// What the reviewer chose, finding by finding, before selection became
    /// everything not left out. It is still accepted so that such a file loads,
    /// but nothing reads it and it is never written.
    #[serde(default, rename = "selections", skip_serializing)]
    _earlier_selections: Option<serde_json::Value>,
    /// The summary being written for each destination.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    summaries: BTreeMap<String, String>,
    /// Read like `left_out`, and never written.
    #[serde(default, skip_serializing)]
    verdict: Option<String>,
    /// The number the next plugin run gets. Absent until a plugin has run.
    #[serde(default = "first_run", skip_serializing_if = "is_first_run")]
    next_run: u64,
    /// What each plugin run did. Parsed one by one, like the findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runs: Vec<serde_json::Value>,
    /// Which `[plugin, key]` pairs a plugin has contributed here, including ones
    /// the reviewer has since removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    contributed: Vec<[String; 2]>,
    /// Read like `left_out`, and never written.
    #[serde(default, skip_serializing)]
    unsaved: Vec<serde_json::Value>,
}

/// The on-disk shape of words kept at one place.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UnsavedField {
    /// `line`, `file`, `change` or `finding`.
    place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    side: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    finding: Option<String>,
    text: String,
}

impl UnsavedField {
    fn of(place: &ComposerPlace, text: &str) -> Self {
        let mut field = Self {
            place: String::new(),
            path: None,
            side: None,
            line: None,
            finding: None,
            text: text.to_owned(),
        };
        match place {
            ComposerPlace::Line { path, side, line } => {
                field.place = "line".to_owned();
                field.path = Some(path.clone());
                field.side = Some(side.token().to_owned());
                field.line = Some(*line);
            }
            ComposerPlace::File { path } => {
                field.place = "file".to_owned();
                field.path = Some(path.clone());
            }
            ComposerPlace::Change => field.place = "change".to_owned(),
            ComposerPlace::Finding(id) => {
                field.place = "finding".to_owned();
                field.finding = Some(id.as_str().to_owned());
            }
        }
        field
    }

    fn into_entry(self) -> Option<(ComposerPlace, String)> {
        let path = |path: Option<String>| path.filter(|path| bounded_field(path));
        let place = match self.place.as_str() {
            "line" => ComposerPlace::Line {
                path: path(self.path)?,
                side: Side::from_token(self.side.as_deref()?)?,
                line: self.line.filter(|line| *line > 0)?,
            },
            "file" => ComposerPlace::File {
                path: path(self.path)?,
            },
            "change" => ComposerPlace::Change,
            "finding" => ComposerPlace::Finding(FindingId::new(self.finding?)),
            _ => return None,
        };
        Some((place, self.text))
    }
}

fn first_run() -> u64 {
    1
}

fn is_first_run(next: &u64) -> bool {
    *next <= 1
}

/// The on-disk shape of one plugin run's record.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RunField {
    number: u64,
    plugin: String,
    title: String,
    analyzer: String,
    started: u64,
    finished: u64,
    comparison: String,
    base: String,
    head: String,
    outcome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    message: String,
    added: usize,
    kept: usize,
    refused: usize,
    marked: usize,
    present: usize,
    refused_off: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    updated: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    withdrawn: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    left: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    held: usize,
    /// What the run did, one by one, parsed one by one. Absent for a run
    /// recorded before effects were kept: "details were not recorded".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effects: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "is_zero")]
    omitted: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undone: Option<UndoneField>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UndoneField {
    at: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    done: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kept: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    not_done: Vec<String>,
}

/// The on-disk shape of one effect of a run.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum EffectField {
    Added {
        id: String,
        key: String,
        text: String,
        place: String,
    },
    Updated {
        before: Box<FindingField>,
        text: String,
        place: String,
    },
    Withdrew {
        before: Box<FindingField>,
    },
    Disagreed {
        id: String,
        key: String,
        text: String,
        place: String,
    },
    WithdrawalKept {
        id: String,
        key: String,
    },
    Marked {
        file: String,
        path: String,
    },
    LeftUnreviewed {
        file: String,
        path: String,
    },
}

/// A finding as an effect kept it, with where an update had carried it.
fn snapshot(field: FindingField) -> Option<Finding> {
    let placement = field
        .carried
        .clone()
        .and_then(|value| serde_json::from_value::<CarriedField>(value).ok())
        .and_then(|field| field.to_carried());
    let finding = field.into_finding()?;
    Some(match placement {
        Some(placement) => finding.with_carried(placement),
        None => finding,
    })
}

impl EffectField {
    fn of(effect: &RunEffect) -> Option<Self> {
        Some(match effect {
            RunEffect::Added {
                id,
                key,
                text,
                place,
            } => Self::Added {
                id: id.as_str().to_owned(),
                key: key.clone(),
                text: text.clone(),
                place: place.clone(),
            },
            RunEffect::Updated {
                before,
                text,
                place,
            } => Self::Updated {
                before: Box::new(FindingField::of(before)),
                text: text.clone(),
                place: place.clone(),
            },
            RunEffect::Withdrew { before } => Self::Withdrew {
                before: Box::new(FindingField::of(before)),
            },
            RunEffect::Disagreed {
                id,
                key,
                text,
                place,
            } => Self::Disagreed {
                id: id.as_str().to_owned(),
                key: key.clone(),
                text: text.clone(),
                place: place.clone(),
            },
            RunEffect::WithdrawalKept { id, key } => Self::WithdrawalKept {
                id: id.as_str().to_owned(),
                key: key.clone(),
            },
            RunEffect::Marked { file, path } => Self::Marked {
                file: file.as_str().to_owned(),
                path: path.clone(),
            },
            RunEffect::LeftUnreviewed { file, path } => Self::LeftUnreviewed {
                file: file.as_str().to_owned(),
                path: path.clone(),
            },
            _ => return None,
        })
    }

    fn into_effect(self) -> Option<RunEffect> {
        let bounded = |value: &str| !value.is_empty() && value.len() <= MAX_FIELD;
        Some(match self {
            Self::Added {
                id,
                key,
                text,
                place,
            } if bounded(&id) && bounded(&key) => RunEffect::Added {
                id: FindingId::new(id),
                key,
                text,
                place,
            },
            Self::Updated {
                before,
                text,
                place,
            } => RunEffect::Updated {
                before: Box::new(snapshot(*before)?),
                text,
                place,
            },
            Self::Withdrew { before } => RunEffect::Withdrew {
                before: Box::new(snapshot(*before)?),
            },
            Self::Disagreed {
                id,
                key,
                text,
                place,
            } if bounded(&id) && bounded(&key) => RunEffect::Disagreed {
                id: FindingId::new(id),
                key,
                text,
                place,
            },
            Self::WithdrawalKept { id, key } if bounded(&id) && bounded(&key) => {
                RunEffect::WithdrawalKept {
                    id: FindingId::new(id),
                    key,
                }
            }
            Self::Marked { file, path } if bounded(&file) && path.len() <= MAX_FIELD => {
                RunEffect::Marked {
                    file: FileId::new(file),
                    path,
                }
            }
            Self::LeftUnreviewed { file, path } if bounded(&file) && path.len() <= MAX_FIELD => {
                RunEffect::LeftUnreviewed {
                    file: FileId::new(file),
                    path,
                }
            }
            _ => return None,
        })
    }
}

impl RunField {
    fn of(run: &RunRecord) -> Self {
        Self {
            number: run.number,
            plugin: run.plugin.clone(),
            title: run.title.clone(),
            analyzer: run.analyzer.clone(),
            started: run.started,
            finished: run.finished,
            comparison: run.comparison.as_str().to_owned(),
            base: run.base_revision.clone(),
            head: run.head_revision.clone(),
            outcome: run.outcome.token().to_owned(),
            message: run.outcome.message().to_owned(),
            added: run.findings_added,
            kept: run.findings_kept,
            refused: run.findings_refused,
            marked: run.marks_recorded,
            present: run.marks_present,
            refused_off: run.marks_refused_off,
            notes: run.notes.clone(),
            updated: run.findings_updated,
            withdrawn: run.findings_withdrawn,
            left: run.findings_left,
            held: run.marks_held,
            effects: run.effects.as_ref().map(|effects| {
                effects
                    .iter()
                    .filter_map(EffectField::of)
                    .filter_map(|field| serde_json::to_value(field).ok())
                    .collect()
            }),
            omitted: run.effects_omitted,
            undone: run.undone.as_ref().map(|undone| UndoneField {
                at: undone.at,
                done: undone.done.clone(),
                kept: undone.kept.clone(),
                not_done: undone.not_done.clone(),
            }),
        }
    }

    fn into_record(self) -> Option<RunRecord> {
        let bounded = |value: &str| !value.is_empty() && value.len() <= MAX_FIELD;
        if self.number == 0
            || ![
                &self.plugin,
                &self.title,
                &self.analyzer,
                &self.comparison,
                &self.base,
                &self.head,
            ]
            .into_iter()
            .all(|value| bounded(value))
        {
            return None;
        }
        let mut omitted = self.omitted;
        let effects = self.effects.map(|values| {
            values
                .into_iter()
                .filter_map(|value| {
                    let effect = serde_json::from_value::<EffectField>(value)
                        .ok()
                        .and_then(EffectField::into_effect);
                    if effect.is_none() {
                        omitted += 1;
                    }
                    effect
                })
                .take(proofread_review::MAX_RUN_EFFECTS)
                .collect()
        });
        Some(RunRecord {
            findings_updated: self.updated,
            findings_withdrawn: self.withdrawn,
            findings_left: self.left,
            marks_held: self.held,
            effects,
            effects_omitted: omitted,
            undone: self.undone.map(|undone| RunUndone {
                at: undone.at,
                done: undone.done,
                kept: undone.kept,
                not_done: undone.not_done,
            }),
            number: self.number,
            plugin: self.plugin,
            title: self.title,
            analyzer: self.analyzer,
            started: self.started,
            finished: self.finished,
            comparison: ComparisonId::new(self.comparison),
            base_revision: self.base,
            head_revision: self.head,
            outcome: RunOutcome::from_token(&self.outcome, &self.message)?,
            findings_added: self.added,
            findings_kept: self.kept,
            findings_refused: self.refused,
            marks_recorded: self.marked,
            marks_present: self.present,
            marks_refused_off: self.refused_off,
            notes: self.notes,
        })
    }
}

/// Who contributed a finding.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OriginField {
    plugin: String,
    title: String,
    run: u64,
    key: String,
    at: u64,
}

impl Document {
    /// A build before the choices file kept these three fields in the draft.
    fn take_inline_choices(&mut self) -> Choices {
        Choices {
            version: 1,
            source: self.source.clone(),
            review: self.review.clone(),
            left_out: std::mem::take(&mut self.left_out),
            verdict: self.verdict.take(),
            unsaved: std::mem::take(&mut self.unsaved),
            ..Choices::default()
        }
    }

    fn of(draft: &ReviewDraft) -> Self {
        Self {
            version: DRAFT_VERSION,
            source: draft.source().as_str().to_owned(),
            review: draft.review().as_str().to_owned(),
            next: draft.next_sequence(),
            findings: draft
                .findings()
                .iter()
                .filter_map(|finding| serde_json::to_value(FindingField::of(finding)).ok())
                .collect(),
            _earlier_selections: None,
            left_out: BTreeMap::new(),
            summaries: draft
                .saved_summaries()
                .map(|(destination, text)| (destination.token().to_owned(), text.to_owned()))
                .collect(),
            verdict: None,
            next_run: draft.next_run_number(),
            runs: draft
                .runs()
                .iter()
                .filter_map(|run| serde_json::to_value(RunField::of(run)).ok())
                .collect(),
            contributed: draft
                .saved_contributions()
                .map(|(plugin, key)| [plugin.to_owned(), key.to_owned()])
                .collect(),
            unsaved: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FindingField {
    id: String,
    text: String,
    against: AgainstField,
    target: TargetField,
    /// Where the last review update left the finding. Absent in a draft no
    /// update has touched, which is how every older draft reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carried: Option<serde_json::Value>,
    /// Who contributed the finding, when a plugin did. Absent on the reviewer's
    /// own findings, which is how every older finding reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<OriginField>,
    /// Whether the reviewer changed a contributed finding's words.
    #[serde(default, skip_serializing_if = "is_false")]
    edited: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CarriedField {
    against: AgainstField,
    place: CarriedPlaceField,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum CarriedPlaceField {
    Comparison,
    File {
        file: FileField,
    },
    Line {
        file: FileField,
        line: LineField,
        moved_from: Option<usize>,
        placed: bool,
    },
    Unmatched {
        file: Option<FileField>,
        reason: String,
        kept: bool,
    },
}

fn file_field(context: &FileContext) -> FileField {
    FileField {
        file: context.file().as_str().to_owned(),
        path: context.path().to_owned(),
        old_path: context.old_path().map(str::to_owned),
    }
}

fn line_field(line: &LineContext) -> LineField {
    LineField {
        side: line.side().token().to_owned(),
        line: line.line(),
        text: line.text().to_owned(),
        before: line.before().to_vec(),
        after: line.after().to_vec(),
    }
}

fn against_field(against: &ComparisonContext) -> AgainstField {
    AgainstField {
        comparison: against.comparison().as_str().to_owned(),
        original: against.original().as_str().to_owned(),
        modified: against.modified().as_str().to_owned(),
        base: against.base_revision().to_owned(),
        head: against.head_revision().to_owned(),
    }
}

fn bounded_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_FIELD
}

fn read_file(field: &FileField) -> Option<FileContext> {
    (bounded_field(&field.file) && field.path.len() <= MAX_FIELD).then(|| {
        FileContext::new(
            FileId::new(field.file.clone()),
            field.path.clone(),
            field.old_path.clone(),
        )
    })
}

fn read_line(field: &LineField) -> Option<LineContext> {
    let side = Side::from_token(&field.side)?;
    (field.line > 0
        && field.text.len() <= MAX_FIELD
        && field
            .before
            .iter()
            .chain(&field.after)
            .all(|text| text.len() <= MAX_FIELD))
    .then(|| {
        LineContext::new(
            side,
            field.line,
            field.text.clone(),
            field.before.clone(),
            field.after.clone(),
        )
    })
}

fn read_against(field: &AgainstField) -> Option<ComparisonContext> {
    [
        &field.comparison,
        &field.original,
        &field.modified,
        &field.base,
        &field.head,
    ]
    .into_iter()
    .all(|value| bounded_field(value))
    .then(|| {
        ComparisonContext::restore(
            ComparisonId::new(field.comparison.clone()),
            SnapshotId::new(field.original.clone()),
            SnapshotId::new(field.modified.clone()),
            field.base.clone(),
            field.head.clone(),
        )
    })
}

impl CarriedField {
    fn of(carried: &Carried) -> Self {
        let place = match carried.place() {
            CarriedPlace::Comparison => CarriedPlaceField::Comparison,
            CarriedPlace::File(file) => CarriedPlaceField::File {
                file: file_field(file),
            },
            CarriedPlace::Line {
                file,
                line,
                moved_from,
                placed,
            } => CarriedPlaceField::Line {
                file: file_field(file),
                line: line_field(line),
                moved_from: *moved_from,
                placed: *placed,
            },
            CarriedPlace::Unmatched { file, reason, kept } => CarriedPlaceField::Unmatched {
                file: file.as_ref().map(file_field),
                reason: reason.token().to_owned(),
                kept: *kept,
            },
        };
        Self {
            against: against_field(carried.against()),
            place,
        }
    }

    fn to_carried(&self) -> Option<Carried> {
        let against = read_against(&self.against)?;
        let place = match &self.place {
            CarriedPlaceField::Comparison => CarriedPlace::Comparison,
            CarriedPlaceField::File { file } => CarriedPlace::File(read_file(file)?),
            CarriedPlaceField::Line {
                file,
                line,
                moved_from,
                placed,
            } => CarriedPlace::Line {
                file: read_file(file)?,
                line: read_line(line)?,
                moved_from: *moved_from,
                placed: *placed,
            },
            CarriedPlaceField::Unmatched { file, reason, kept } => CarriedPlace::Unmatched {
                file: match file {
                    Some(file) => Some(read_file(file)?),
                    None => None,
                },
                reason: UnmatchedReason::from_token(reason)?,
                kept: *kept,
            },
        };
        Some(Carried::new(against, place))
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AgainstField {
    comparison: String,
    original: String,
    modified: String,
    base: String,
    head: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileField {
    file: String,
    path: String,
    old_path: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LineField {
    side: String,
    line: usize,
    text: String,
    before: Vec<String>,
    after: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TargetField {
    Comparison,
    File { file: FileField },
    Line { file: FileField, line: LineField },
}

impl FindingField {
    fn of(finding: &Finding) -> Self {
        let file = |context: &FileContext| FileField {
            file: context.file().as_str().to_owned(),
            path: context.path().to_owned(),
            old_path: context.old_path().map(str::to_owned),
        };
        let against = finding.written_against();
        Self {
            id: finding.id().as_str().to_owned(),
            text: finding.text().to_owned(),
            against: AgainstField {
                comparison: against.comparison().as_str().to_owned(),
                original: against.original().as_str().to_owned(),
                modified: against.modified().as_str().to_owned(),
                base: against.base_revision().to_owned(),
                head: against.head_revision().to_owned(),
            },
            carried: finding
                .carried()
                .and_then(|carried| serde_json::to_value(CarriedField::of(carried)).ok()),
            origin: finding.origin().map(|origin| OriginField {
                plugin: origin.plugin().to_owned(),
                title: origin.title().to_owned(),
                run: origin.run(),
                key: origin.key().to_owned(),
                at: origin.at(),
            }),
            edited: finding.edited_by_reviewer(),
            target: match finding.target() {
                FindingTarget::File(context) => TargetField::File {
                    file: file(context),
                },
                FindingTarget::Line(context, line) => TargetField::Line {
                    file: file(context),
                    line: LineField {
                        side: line.side().token().to_owned(),
                        line: line.line(),
                        text: line.text().to_owned(),
                        before: line.before().to_vec(),
                        after: line.after().to_vec(),
                    },
                },
                // A target this build does not know is the whole comparison:
                // the words are kept, and nothing is invented about where.
                _ => TargetField::Comparison,
            },
        }
    }

    /// The finding, when every field is within what this build restores.
    fn into_finding(self) -> Option<Finding> {
        let bounded = |value: &str| !value.is_empty() && value.len() <= MAX_FIELD;
        let against = self.against;
        if ![
            &self.id,
            &against.comparison,
            &against.original,
            &against.modified,
            &against.base,
            &against.head,
        ]
        .into_iter()
        .all(|value| bounded(value))
        {
            return None;
        }
        let file = |field: FileField| {
            (bounded(&field.file) && field.path.len() <= MAX_FIELD)
                .then(|| FileContext::new(FileId::new(field.file), field.path, field.old_path))
        };
        let target = match self.target {
            TargetField::Comparison => FindingTarget::Comparison,
            TargetField::File { file: field } => FindingTarget::File(file(field)?),
            TargetField::Line { file: field, line } => {
                let side = Side::from_token(&line.side)?;
                if line.line == 0
                    || line.text.len() > MAX_FIELD
                    || line
                        .before
                        .iter()
                        .chain(&line.after)
                        .any(|text| text.len() > MAX_FIELD)
                {
                    return None;
                }
                FindingTarget::Line(
                    file(field)?,
                    LineContext::new(side, line.line, line.text, line.before, line.after),
                )
            }
        };
        let origin = match self.origin {
            Some(field) => {
                if !bounded(&field.plugin)
                    || !bounded(&field.title)
                    || !bounded(&field.key)
                    || field.key.chars().count() > MAX_KEY_CHARS
                {
                    return None;
                }
                Some(FindingOrigin::new(
                    field.plugin,
                    field.title,
                    field.run,
                    field.key,
                    field.at,
                ))
            }
            None => None,
        };
        let finding = Finding::restore(
            FindingId::new(self.id),
            self.text,
            ComparisonContext::restore(
                ComparisonId::new(against.comparison),
                SnapshotId::new(against.original),
                SnapshotId::new(against.modified),
                against.base,
                against.head,
            ),
            target,
        )
        .ok()?;
        Some(match origin {
            Some(origin) => finding.with_origin(origin, self.edited),
            None => finding,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::Delivered;

    #[test]
    fn unsent_replies_are_kept_beside_the_draft_without_touching_its_findings() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let before = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (path.clone(), std::fs::read(&path).unwrap()))
            .collect::<Vec<_>>();

        let replies = SavedReplies {
            texts: BTreeMap::from([("github/1001".to_owned(), "I will fix it.".to_owned())]),
            attempts: BTreeMap::new(),
        };
        store.save_replies(&saved.key(), &replies).unwrap();
        assert_eq!(store.load_replies(&saved.key()), replies);
        // The findings' own file is byte-for-byte what it was, and still loads.
        for (path, bytes) in before {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        assert_eq!(store.load(&saved.key()), saved);

        // Another review has its own.
        let other = ReviewId::new("another");
        assert_eq!(
            store.load_replies(&ReviewKey::new(saved.source().clone(), other)),
            SavedReplies::default()
        );
        // Clearing the last reply removes the file.
        store
            .save_replies(&saved.key(), &SavedReplies::default())
            .unwrap();
        assert_eq!(store.load_replies(&saved.key()), SavedReplies::default());
    }

    /// Files as the build before the store moved crates wrote them, at the
    /// names it gave them: nothing here is produced by this crate's writer or
    /// its path helper, so a changed name, field or version fails the load.
    #[test]
    fn replies_and_choices_written_before_the_store_moved_still_load() {
        let dir = TempDir::new().unwrap();
        let drafts = dir.path().join("drafts");
        std::fs::create_dir_all(&drafts).unwrap();
        std::fs::write(
            drafts.join("18159c94cadc4c4259e1c8a75df26533.json"),
            r#"{"version":1,"source":"forge/github","review":"forge/github/review/octo/proofread#12","next":1,"findings":[]}"#,
        )
        .unwrap();
        std::fs::write(
            drafts.join("18159c94cadc4c4259e1c8a75df26533.replies.json"),
            r#"{"version":1,"source":"forge/github","review":"forge/github/review/octo/proofread#12","replies":{"github/1001":"An unsent reply"}}"#,
        )
        .unwrap();
        std::fs::write(
            drafts.join("18159c94cadc4c4259e1c8a75df26533.choices.json"),
            r#"{"version":1,"source":"forge/github","review":"forge/github/review/octo/proofread#12","verdict":"request-changes"}"#,
        )
        .unwrap();

        let key = ReviewKey::new(
            ReviewSourceId::new("forge/github"),
            ReviewId::new("forge/github/review/octo/proofread#12"),
        );
        let store = store(&dir);
        assert_eq!(
            store.load_replies(&key).texts,
            BTreeMap::from([("github/1001".to_owned(), "An unsent reply".to_owned())])
        );
        assert_eq!(
            store.load(&key).verdict(),
            Some(proofread_review::Verdict::RequestChanges)
        );
    }

    #[test]
    fn a_damaged_replies_file_is_no_replies_not_a_failure() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        let replies = SavedReplies {
            texts: BTreeMap::from([("github/1".to_owned(), "x".to_owned())]),
            attempts: BTreeMap::new(),
        };
        store.save_replies(&saved.key(), &replies).unwrap();
        let file = store.replies_file(&saved.key());
        for garbage in [&b"{ nope"[..], b"", b"{\"version\":99}"] {
            std::fs::write(&file, garbage).unwrap();
            assert_eq!(store.load_replies(&saved.key()), SavedReplies::default());
        }
    }

    /// An attempt that was never confirmed survives a restart with the text it
    /// carried, a file written before attempts existed still loads, and an
    /// ordinary file keeps the oldest version so an older build reads it.
    #[test]
    fn an_unconfirmed_attempt_is_kept_and_old_files_still_load() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        let attempt = ReplyAttempt {
            at: 1_770_000_000,
            account: Some("grace".to_owned()),
            text: "Sent text.".to_owned(),
        };
        let replies = SavedReplies {
            texts: BTreeMap::from([("github/1001".to_owned(), "Sent text.".to_owned())]),
            attempts: BTreeMap::from([("github/1001".to_owned(), attempt.clone())]),
        };
        store.save_replies(&saved.key(), &replies).unwrap();
        assert_eq!(store.load_replies(&saved.key()), replies);
        let file = store.replies_file(&saved.key());
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(written["version"], 2);
        assert_eq!(written["unconfirmed"]["github/1001"]["account"], "grace");

        // Only an attempt needs the newer version.
        let plain = SavedReplies {
            attempts: BTreeMap::new(),
            ..replies
        };
        store.save_replies(&saved.key(), &plain).unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(written["version"], 1);
        assert!(written.get("unconfirmed").is_none());

        // A version-1 file as an older build wrote it.
        let old = format!(
            r#"{{"version":1,"source":"{}","review":"{}","replies":{{"github/7":"Old reply."}}}}"#,
            saved.source().as_str(),
            saved.review().as_str()
        );
        std::fs::write(&file, old).unwrap();
        let loaded = store.load_replies(&saved.key());
        assert_eq!(loaded.texts["github/7"], "Old reply.");
        assert!(loaded.attempts.is_empty());
    }
    use proofread_comparison::Side;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonContext, ComparisonId, Content, FileId, FileSide,
        FindingTarget, ReviewId, ReviewSourceId, Snapshot, SnapshotId,
    };
    use tempfile::TempDir;

    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("aaa"), "main"),
            Snapshot::new(SnapshotId::new("bbb"), "topic"),
            [ChangedFile::new(
                FileId::new("new.txt"),
                FileSide::present("old.txt", Content::text("a\nb\nc\n")),
                FileSide::present("new.txt", Content::text("a\nB\nc\n")),
            )],
        )
    }

    fn draft(review: &str) -> ReviewDraft {
        let c = comparison();
        let mut draft = ReviewDraft::new(ReviewSourceId::new("git/repo"), ReviewId::new(review));
        let context = ComparisonContext::new(&c, "aaa111", "bbb222");
        draft
            .add(
                "whole\nthing, with \"quotes\" and ünïcode",
                context.clone(),
                FindingTarget::Comparison,
            )
            .unwrap();
        draft
            .add(
                "file",
                context.clone(),
                FindingTarget::file(&c, &FileId::new("new.txt")).unwrap(),
            )
            .unwrap();
        draft
            .add(
                "line",
                context,
                FindingTarget::line(&c, &FileId::new("new.txt"), Side::Modified, 2).unwrap(),
            )
            .unwrap();
        draft
    }

    fn store(dir: &TempDir) -> DraftStore {
        DraftStore::new(ReviewFiles::in_directory(dir.path().join("drafts")))
    }

    #[test]
    fn a_saved_draft_reads_back_exactly() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        store(&dir).save(&saved).expect("saved");
        let loaded = store(&dir).load(&saved.key());
        assert_eq!(loaded, saved);
    }

    #[test]
    fn where_an_update_left_each_finding_is_kept_beside_what_it_was_written_on() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let moved = Comparison::new(
            ComparisonId::new("c2"),
            Snapshot::new(SnapshotId::new("aaa2"), "main"),
            Snapshot::new(SnapshotId::new("bbb2"), "topic"),
            [ChangedFile::new(
                FileId::new("new.txt"),
                FileSide::present("old.txt", Content::text("a\nB\nc\n")),
                FileSide::present("new.txt", Content::text("z\na\nX\nc\n")),
            )],
        );
        saved.carry_forward(&moved, &ComparisonContext::new(&moved, "aaa222", "bbb333"));
        assert!(
            saved
                .findings()
                .iter()
                .any(|finding| finding.is_unmatched())
        );
        store(&dir).save(&saved).unwrap();
        let loaded = store(&dir).load(&saved.key());
        assert_eq!(loaded, saved);
        let line = &loaded.findings()[2];
        assert!(matches!(line.target(), FindingTarget::Line(_, anchor) if anchor.text() == "B"));
        assert!(line.carried().is_some());
    }

    #[test]
    fn a_draft_written_before_updates_existed_still_loads_with_nothing_carried() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        // Saved with no `carried` key at all, as every older draft is.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("carried"), "{text}");
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.findings().len(), 3);
        assert!(
            loaded
                .findings()
                .iter()
                .all(|finding| finding.carried().is_none())
        );
    }

    fn contributed_draft() -> ReviewDraft {
        let c = comparison();
        let mut saved = draft("main..topic");
        let context = ComparisonContext::new(&c, "aaa111", "bbb222");
        let number = saved.take_run_number();
        saved
            .add_contributed(
                "from the linter",
                context,
                FindingTarget::line(&c, &FileId::new("new.txt"), Side::Modified, 2).unwrap(),
                FindingOrigin::new(
                    "dev.example.lint",
                    "Lint \u{e9}",
                    number,
                    "rule-7",
                    1_700_000_000,
                ),
            )
            .unwrap();
        let id = saved.findings()[3].id().clone();
        saved.edit(&id, "from the linter, reworded").unwrap();
        saved.record_run(RunRecord {
            number,
            plugin: "dev.example.lint".into(),
            title: "Lint \u{e9}".into(),
            analyzer: "lint".into(),
            started: 1_700_000_000,
            finished: 1_700_000_005,
            comparison: ComparisonId::new("c"),
            base_revision: "aaa111".into(),
            head_revision: "bbb222".into(),
            outcome: RunOutcome::Failed("it threw".into()),
            findings_added: 1,
            findings_kept: 2,
            findings_refused: 3,
            marks_recorded: 4,
            marks_present: 5,
            marks_refused_off: 6,
            notes: vec!["finding 2: no such file".into()],
            findings_updated: 0,
            findings_withdrawn: 0,
            findings_left: 0,
            marks_held: 0,
            effects: None,
            effects_omitted: 0,
            undone: None,
        });
        saved
    }

    #[test]
    fn attribution_edits_runs_and_contributed_keys_survive_a_restart() {
        let dir = TempDir::new().unwrap();
        let saved = contributed_draft();
        store(&dir).save(&saved).unwrap();
        let loaded = store(&dir).load(&saved.key());
        assert_eq!(loaded, saved);
        let finding = &loaded.findings()[3];
        assert_eq!(finding.origin().unwrap().title(), "Lint \u{e9}");
        assert!(finding.edited_by_reviewer());
        assert!(loaded.has_contribution("dev.example.lint", "rule-7"));
        assert_eq!(loaded.runs().len(), 1);
        assert_eq!(loaded.next_run_number(), 2);
    }

    #[test]
    fn a_draft_with_no_plugin_run_writes_none_of_the_new_keys_and_older_files_load() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&file).unwrap();
        for key in ["origin", "edited", "next_run", "runs", "contributed"] {
            assert!(!text.contains(&format!("\"{key}\"")), "{key}: {text}");
        }
        let loaded = store.load(&saved.key());
        assert!(loaded.findings().iter().all(|f| f.origin().is_none()));
        assert!(loaded.runs().is_empty());
        assert_eq!(loaded.next_run_number(), 1);
    }

    #[test]
    fn a_runs_effects_before_states_and_undo_survive_a_restart() {
        let dir = TempDir::new().unwrap();
        let mut saved = contributed_draft();
        let before = saved.findings()[3].clone();
        let mut record = saved.runs()[0].clone();
        record.findings_updated = 1;
        record.findings_withdrawn = 1;
        record.findings_left = 2;
        record.marks_held = 1;
        record.effects = Some(vec![
            RunEffect::Added {
                id: before.id().clone(),
                key: "rule-7".into(),
                text: "from the linter".into(),
                place: "new.txt line 2".into(),
            },
            RunEffect::Updated {
                before: Box::new(before.clone()),
                text: "now".into(),
                place: "new.txt".into(),
            },
            RunEffect::Withdrew {
                before: Box::new(before.clone()),
            },
            RunEffect::Disagreed {
                id: before.id().clone(),
                key: "k".into(),
                text: "says".into(),
                place: "p".into(),
            },
            RunEffect::WithdrawalKept {
                id: before.id().clone(),
                key: "k".into(),
            },
            RunEffect::Marked {
                file: FileId::new("a.txt"),
                path: "a.txt".into(),
            },
            RunEffect::LeftUnreviewed {
                file: FileId::new("b.txt"),
                path: "b.txt".into(),
            },
        ]);
        record.effects_omitted = 4;
        record.undone = Some(RunUndone {
            at: 9,
            done: vec!["removed 1 finding".into()],
            kept: vec!["kept: sent".into()],
            not_done: vec!["could not save".into()],
        });
        saved.record_run(record.clone());
        let store = store(&dir);
        store.save(&saved).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.runs()[0], record);
    }

    #[test]
    fn a_run_recorded_before_effects_existed_loads_with_no_details() {
        let dir = TempDir::new().unwrap();
        let saved = contributed_draft();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&file).unwrap();
        for key in ["effects", "undone", "updated", "withdrawn", "left", "held"] {
            assert!(!text.contains(&format!("\"{key}\"")), "{key}");
        }
        let loaded = store.load(&saved.key());
        assert!(loaded.runs()[0].effects.is_none());
        assert!(loaded.runs()[0].undone.is_none());
    }

    #[test]
    fn a_damaged_effect_costs_only_itself_and_is_counted_as_not_itemized() {
        let dir = TempDir::new().unwrap();
        let mut saved = contributed_draft();
        let mut record = saved.runs()[0].clone();
        record.effects = Some(vec![RunEffect::Marked {
            file: FileId::new("a.txt"),
            path: "a.txt".into(),
        }]);
        saved.record_run(record);
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        value["runs"][0]["effects"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"kind": "nonsense"}));
        std::fs::write(&file, serde_json::to_string(&value).unwrap()).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.runs()[0].effects.as_ref().unwrap().len(), 1);
        assert_eq!(loaded.runs()[0].effects_omitted, 1);
    }

    #[test]
    fn a_damaged_run_record_costs_only_itself() {
        let dir = TempDir::new().unwrap();
        let saved = contributed_draft();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        value["runs"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"number": "x"}));
        std::fs::write(&file, serde_json::to_string(&value).unwrap()).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.runs().len(), 1);
        assert_eq!(loaded.findings().len(), 4);
    }

    fn only_file(dir: &TempDir) -> PathBuf {
        std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| !path.to_string_lossy().ends_with(".choices.json"))
            .unwrap()
    }

    #[test]
    fn the_verdict_survives_and_an_older_file_loads_with_none() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir);
        let mut saved = draft("main..topic");
        store.save(&saved).unwrap();
        let path = store.file(&saved.key());
        assert!(
            !std::fs::read_to_string(&path).unwrap().contains("verdict"),
            "a draft with no verdict writes no such key"
        );
        assert_eq!(store.load(&saved.key()).verdict(), None);

        saved.set_verdict(Some(proofread_review::Verdict::RequestChanges));
        store.save(&saved).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(
            loaded.verdict(),
            Some(proofread_review::Verdict::RequestChanges)
        );
        assert_eq!(loaded, saved);

        // A token this build does not know is no verdict.
        let choices = store.choices_file(&saved.key());
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&choices).unwrap()).unwrap();
        value["verdict"] = serde_json::json!("abstain");
        std::fs::write(&choices, value.to_string()).unwrap();
        assert_eq!(store.load(&saved.key()).verdict(), None);
    }

    #[test]
    fn what_is_left_out_per_destination_and_the_summary_survive() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let first = saved.findings()[0].id().clone();
        let line = saved.findings()[2].id().clone();
        saved.leave_out(Destination::Forge, &first).unwrap();
        saved.leave_out(Destination::Handoff, &line).unwrap();
        saved
            .set_summary(Destination::Forge, "Two things\nto fix.")
            .unwrap();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded, saved);
        let none = Delivered::none();
        assert!(!loaded.is_selected(Destination::Forge, &first, &none));
        assert!(loaded.is_selected(Destination::Handoff, &first, &none));
        assert!(loaded.is_selected(Destination::Forge, &line, &none));
        assert!(!loaded.is_selected(Destination::Handoff, &line, &none));
        assert_eq!(loaded.summary(Destination::Forge), "Two things\nto fix.");

        // A draft with nothing left out writes no such key, and loads with
        // everything selected.
        let plain = draft("other");
        store.save(&plain).unwrap();
        let text = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .find(|text| text.contains("\"other\""))
            .unwrap();
        assert!(
            !text.contains("left_out") && !text.contains("selections"),
            "{text}"
        );
        let reread = store.load(&plain.key());
        assert_eq!(reread.selected(Destination::Forge, &none).len(), 3);
        assert_eq!(reread.summary(Destination::Forge), "");

        // A left-out entry naming a finding the file no longer holds, or a
        // destination this build does not know, is dropped.
        let path = store.choices_file(&saved.key());
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["left_out"]["forge"]
            .as_array_mut()
            .unwrap()
            .push("finding-99".into());
        value["left_out"]["somewhere-else"] = serde_json::json!(["finding-1"]);
        std::fs::write(&path, value.to_string()).unwrap();
        let tolerant = store.load(&saved.key());
        assert_eq!(tolerant.selected(Destination::Forge, &none).len(), 2);
        assert_eq!(tolerant.selected(Destination::Handoff, &none).len(), 2);
    }

    #[test]
    fn when_findings_were_handed_off_survives_and_a_draft_without_it_loads() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let first = saved.findings()[0].id().clone();
        let none = Delivered::none();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let before = std::fs::read_to_string(store.file(&saved.key())).unwrap();
        assert!(
            store
                .load(&saved.key())
                .selected(Destination::Handoff, &none)
                .len()
                == 3
        );

        saved.mark_handed_off(std::slice::from_ref(&first), 1_700_000_000);
        store.save(&saved).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded, saved);
        assert_eq!(loaded.handed_off_at(&first), Some(1_700_000_000));
        assert_eq!(loaded.selected(Destination::Handoff, &none).len(), 2);
        // The draft file itself is what an earlier build reads, with
        // unknown keys refused: it is unchanged, and the record is kept beside.
        let after = std::fs::read_to_string(store.file(&saved.key())).unwrap();
        assert_eq!(before, after);
        assert!(
            std::fs::read_to_string(store.choices_file(&saved.key()))
                .unwrap()
                .contains("handed_off")
        );
        // A record for a finding the draft does not hold is dropped.
        let path = store.choices_file(&saved.key());
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["handed_off"]["finding-99"] = 5.into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert_eq!(store.load(&saved.key()).saved_handed_off().count(), 1);
    }

    #[test]
    fn a_draft_saved_before_selection_was_everything_not_left_out_loads_with_nothing_left_out() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let path = only_file(&dir);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        // As the earlier build wrote it: the findings chosen, by destination.
        value["selections"] = serde_json::json!({
            "forge": ["finding-1"],
            "handoff": ["finding-2", "finding-99"],
            "somewhere-else": ["finding-3"],
        });
        value["summaries"] = serde_json::json!({"forge": "Kept."});
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = store.load(&saved.key());
        let none = Delivered::none();
        assert_eq!(loaded.findings().len(), 3, "the file is not refused");
        for destination in [Destination::Forge, Destination::Handoff] {
            assert_eq!(
                loaded.selected(destination, &none).len(),
                3,
                "what was chosen then is not carried over: nothing is left out"
            );
        }
        assert_eq!(loaded.saved_left_out().count(), 0);
        assert_eq!(
            loaded.summary(Destination::Forge),
            "Kept.",
            "the file's other keys are still read"
        );

        // Saving it again writes the new format, without the earlier key.
        store.save(&loaded).unwrap();
        let again = std::fs::read_to_string(only_file(&dir)).unwrap();
        assert!(!again.contains("selections"), "{again}");
    }

    /// The draft document as the build before this change read it: the same
    /// keys, with any other refused, and the same nested findings and runs.
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OlderDocument {
        version: u32,
        source: String,
        review: String,
        next: u64,
        findings: Vec<serde_json::Value>,
        #[serde(default)]
        selections: BTreeMap<String, Vec<String>>,
        #[serde(default)]
        summaries: BTreeMap<String, String>,
        #[serde(default)]
        next_run: Option<u64>,
        #[serde(default)]
        runs: Vec<serde_json::Value>,
        #[serde(default)]
        contributed: Vec<[String; 2]>,
    }

    #[test]
    fn a_draft_with_choices_is_still_read_by_the_build_before_them() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let id = saved.findings()[0].id().clone();
        saved.leave_out(Destination::Forge, &id).unwrap();
        saved.set_verdict(Some(proofread_review::Verdict::RequestChanges));
        saved
            .keep_unsaved(ComposerPlace::Change, "half a thought")
            .unwrap();
        saved.set_summary(Destination::Handoff, "Outcome").unwrap();
        let store = store(&dir);
        store.save(&saved).unwrap();

        let text = std::fs::read_to_string(only_file(&dir)).unwrap();
        let older: OlderDocument = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("an older build would refuse it: {error}\n{text}"));
        assert_eq!(older.version, 1);
        assert_eq!(older.findings.len(), 3);
        for value in older.findings {
            serde_json::from_value::<FindingField>(value).expect("an older build reads a finding");
        }
        assert_eq!(older.summaries["handoff"], "Outcome");

        // The choices are kept, in a file of their own, and read back.
        let loaded = store.load(&saved.key());
        assert_eq!(loaded, saved);
        assert!(store.choices_file(&saved.key()).is_file());
    }

    #[test]
    fn the_choices_file_is_tolerant_and_dropping_the_last_choice_removes_it() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let id = saved.findings()[0].id().clone();
        saved.leave_out(Destination::Forge, &id).unwrap();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let path = store.choices_file(&saved.key());

        // A key this build does not know, and a finding that is gone, cost nothing.
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["from_the_future"] = serde_json::json!(true);
        value["left_out"]["forge"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("finding-99"));
        std::fs::write(&path, value.to_string()).unwrap();
        assert_eq!(store.load(&saved.key()), saved);

        // Unreadable: nothing left out, no verdict, no kept words, and the
        // findings are all there.
        std::fs::write(&path, b"{ not json").unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.findings().len(), 3);
        assert_eq!(loaded.saved_left_out().count(), 0);

        // Absent: the same.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(store.load(&saved.key()).saved_left_out().count(), 0);

        // Choosing nothing again leaves no file behind.
        store.save(&saved).unwrap();
        assert!(path.is_file());
        let mut cleared = saved.clone();
        cleared
            .put_in(Destination::Forge, &id, &Delivered::none())
            .unwrap();
        store.save(&cleared).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_draft_written_with_the_choices_inside_it_loads_and_moves_them_on_the_next_save() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let id = saved.findings()[0].id().clone();
        saved.leave_out(Destination::Forge, &id).unwrap();
        saved.set_verdict(Some(proofread_review::Verdict::Comment));
        let store = store(&dir);
        store.save(&saved).unwrap();
        // As the branch before this change wrote it: the choices in the draft.
        let path = store.file(&saved.key());
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["left_out"] = serde_json::json!({"forge": [id.as_str()]});
        value["verdict"] = serde_json::json!("comment");
        std::fs::write(&path, value.to_string()).unwrap();
        std::fs::remove_file(store.choices_file(&saved.key())).unwrap();

        let loaded = store.load(&saved.key());
        assert_eq!(loaded, saved);
        store.save(&loaded).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("left_out") && !text.contains("verdict"),
            "{text}"
        );
        assert_eq!(store.load(&saved.key()), saved);
    }

    #[test]
    fn a_failed_finding_write_preserves_the_paused_new_finding_or_edit() {
        for editing in [false, true] {
            let dir = TempDir::new().unwrap();
            let store = store(&dir);
            let mut before = draft("main..topic");
            let place = if editing {
                ComposerPlace::Finding(before.findings()[0].id().clone())
            } else {
                ComposerPlace::Change
            };
            before.keep_unsaved(place.clone(), "paused words").unwrap();
            store.save(&before).unwrap();
            let mut after = before.clone();
            match &place {
                ComposerPlace::Finding(id) => after.edit(id, "finished words").unwrap(),
                _ => {
                    after
                        .add(
                            "finished words",
                            ComparisonContext::new(&comparison(), "a", "b"),
                            FindingTarget::Comparison,
                        )
                        .unwrap();
                }
            }
            after.discard_unsaved(&place);

            // Refuse only the main replacement, leaving the choices directory
            // writable. Restore the previous main file as a failed rename does.
            let main = store.file(&before.key());
            let backup = dir.path().join("previous");
            std::fs::rename(&main, &backup).unwrap();
            std::fs::create_dir(&main).unwrap();
            assert!(store.save(&after).is_err());
            std::fs::remove_dir(&main).unwrap();
            std::fs::rename(backup, &main).unwrap();
            assert_eq!(store.load(&before.key()), before);

            // Now interrupt the other half. Reopening may offer the paused
            // words as well, but must already show the completed finding.
            let sidecar = store.choices_file(&before.key());
            let backup = dir.path().join("previous-choices");
            std::fs::rename(&sidecar, &backup).unwrap();
            std::fs::create_dir(&sidecar).unwrap();
            assert!(store.save(&after).is_err());
            std::fs::remove_dir(&sidecar).unwrap();
            std::fs::rename(backup, sidecar).unwrap();
            assert_eq!(store.load(&before.key()).findings(), after.findings());
            store.save(&after).unwrap();
            assert_eq!(store.load(&before.key()), after);
        }
    }

    #[test]
    fn a_failed_choices_migration_keeps_the_legacy_draft_intact() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir);
        let mut saved = draft("old");
        saved.keep_unsaved(ComposerPlace::Change, "paused").unwrap();
        store.save(&saved).unwrap();
        let main = store.file(&saved.key());
        let sidecar = store.choices_file(&saved.key());
        let mut legacy: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&main).unwrap()).unwrap();
        legacy["unsaved"] = serde_json::json!([{"place":"change", "text":"paused"}]);
        std::fs::write(&main, legacy.to_string()).unwrap();
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        assert_eq!(store.load(&saved.key()), saved);
        assert!(store.save(&saved).is_err());
        assert_eq!(store.load(&saved.key()), saved);
    }

    #[test]
    fn words_not_saved_as_a_finding_survive_a_restart_by_place() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let finding = saved.findings()[0].id().clone();
        let line = ComposerPlace::Line {
            path: "new.txt".into(),
            side: Side::Original,
            line: 2,
        };
        saved.keep_unsaved(line.clone(), "half a\nthought").unwrap();
        saved
            .keep_unsaved(
                ComposerPlace::File {
                    path: "new.txt".into(),
                },
                "file words",
            )
            .unwrap();
        saved
            .keep_unsaved(ComposerPlace::Change, "whole change words")
            .unwrap();
        saved
            .keep_unsaved(ComposerPlace::Finding(finding.clone()), "a new wording")
            .unwrap();
        let store = store(&dir);
        store.save(&saved).unwrap();

        let loaded = store.load(&saved.key());
        assert_eq!(loaded, saved);
        assert_eq!(loaded.unsaved(&line), Some("half a\nthought"));
        assert_eq!(
            loaded.unsaved(&ComposerPlace::Change),
            Some("whole change words")
        );
        assert_eq!(
            loaded.unsaved(&ComposerPlace::Finding(finding)),
            Some("a new wording")
        );

        // The version is not raised, and a draft with no such words writes no key.
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(only_file(&dir)).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
        let plain = draft("other");
        store.save(&plain).unwrap();
        let text = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .find(|text| text.contains("\"other\""))
            .unwrap();
        assert!(!text.contains("unsaved"), "{text}");

        // One entry this build cannot read costs only itself.
        let path = store.choices_file(&saved.key());
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["unsaved"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"place": "somewhere-else", "text": "lost"}));
        value["unsaved"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"place": "finding", "finding": "finding-99", "text": "gone"}));
        std::fs::write(&path, value.to_string()).unwrap();
        let tolerant = store.load(&saved.key());
        assert_eq!(tolerant.unsaved_places().count(), 4);
    }

    #[test]
    fn a_placement_this_build_cannot_read_costs_only_the_placement() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let same = comparison();
        saved.carry_forward(&same, &ComparisonContext::new(&same, "a", "b"));
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&file).unwrap().replace(
            "\"state\": \"comparison\"",
            "\"state\": \"from-the-future\"",
        );
        std::fs::write(&file, text).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.findings().len(), 3, "no finding is lost");
    }

    #[test]
    fn a_review_with_nothing_saved_has_an_empty_draft() {
        let dir = TempDir::new().unwrap();
        let loaded = store(&dir).load(&ReviewKey::new(
            ReviewSourceId::new("git/repo"),
            ReviewId::new("x"),
        ));
        assert!(loaded.findings().is_empty());
        assert_eq!(loaded.review().as_str(), "x");
    }

    #[test]
    fn drafts_of_separate_reviews_are_kept_apart() {
        let dir = TempDir::new().unwrap();
        let first = draft("main..one");
        let mut second =
            ReviewDraft::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        second
            .add(
                "only here",
                ComparisonContext::new(&comparison(), "a", "b"),
                FindingTarget::Comparison,
            )
            .unwrap();
        store(&dir).save(&first).unwrap();
        store(&dir).save(&second).unwrap();
        assert_eq!(store(&dir).load(&first.key()), first);
        assert_eq!(store(&dir).load(&second.key()), second);
    }

    #[test]
    fn a_corrupt_draft_file_is_an_empty_draft_not_a_failure() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        for garbage in [
            &b"{ not json"[..],
            b"",
            b"\xff\xfe\x00",
            b"{\"version\":99}",
        ] {
            std::fs::write(&file, garbage).unwrap();
            let loaded = store.load(&saved.key());
            assert!(loaded.findings().is_empty(), "{garbage:?}");
        }
        let huge = vec![b' '; MAX_DRAFT_BYTES + 10];
        std::fs::write(&file, huge).unwrap();
        assert!(store.load(&saved.key()).findings().is_empty());
        // The reviewer can keep writing: the next save replaces the bad file.
        store.save(&saved).unwrap();
        assert_eq!(store.load(&saved.key()), saved);
    }

    #[test]
    fn a_file_that_belongs_to_another_review_is_not_taken_for_this_one() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("main..topic", "main..other");
        std::fs::write(&file, text).unwrap();
        assert!(store.load(&saved.key()).findings().is_empty());
    }

    #[test]
    fn a_finding_that_cannot_be_restored_does_not_cost_the_others() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("\"text\": \"file\"", "\"text\": \"  \"");
        std::fs::write(&file, text).unwrap();
        let loaded = store.load(&saved.key());
        assert_eq!(loaded.findings().len(), 2);
    }

    #[test]
    fn a_draft_too_large_to_read_back_is_refused_rather_than_written() {
        let dir = TempDir::new().unwrap();
        let c = comparison();
        let context = ComparisonContext::new(&c, "a", "b");
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        // Control characters expand six-fold in JSON, which is the worst case.
        let text = "\u{1}".repeat(proofread_review::MAX_FINDING_CHARS);
        for _ in 0..proofread_review::MAX_FINDINGS {
            draft
                .add(text.clone(), context.clone(), FindingTarget::Comparison)
                .unwrap();
        }
        assert!(store(&dir).save(&draft).is_err());
        assert!(
            !dir.path().join("drafts").exists()
                || std::fs::read_dir(dir.path().join("drafts"))
                    .unwrap()
                    .count()
                    == 0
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
        let store = DraftStore::new(ReviewFiles::in_directory("/state/drafts"));
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        assert_eq!(
            store.file(&key),
            PathBuf::from("/state/drafts/989beb5857cfc30ecc2f4bef0619dec3.json")
        );
        assert_eq!(
            store.replies_file(&key),
            PathBuf::from("/state/drafts/989beb5857cfc30ecc2f4bef0619dec3.replies.json")
        );
    }
}
