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
//! Writing is atomic (a torn write leaves the previous draft intact) and
//! bounded: a draft larger than this owner will read back is refused rather
//! than written. Reading is tolerant by design: a missing, unreadable,
//! oversized, malformed, newer-versioned or mismatched file means "nothing
//! saved yet", never a failed start, and a single finding that cannot be
//! restored does not take the others with it. Which review is open, and where
//! the reviewer was reading, is not stored here: that belongs to restoring the
//! workspace, which finds its draft through the same review identity.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::PathBuf;

use proofread_review::{
    Carried, CarriedPlace, ComparisonContext, ComparisonId, Destination, FileContext, FileId,
    Finding, FindingId, FindingTarget, LineContext, ReviewDraft, ReviewId, ReviewSourceId, Side,
    SnapshotId, UnmatchedReason,
};
use serde::{Deserialize, Serialize};

use crate::state::{StateStore, replace_atomically};

/// The only document version this build writes and understands.
const DRAFT_VERSION: u32 = 1;

/// The most bytes one draft file may hold, read or written.
const MAX_DRAFT_BYTES: usize = 8 * 1024 * 1024;

/// The longest identity, path or revision kept for one field.
const MAX_FIELD: usize = 4096;

/// Where this device keeps its private review drafts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DraftStore {
    directory: PathBuf,
}

impl DraftStore {
    /// The drafts directory that belongs to the application state at `state`.
    ///
    /// It is a sibling of the workspace file, so one state directory holds
    /// both and a host that supplies no state keeps no drafts either.
    pub(crate) fn beside(state: &StateStore) -> Self {
        let directory = state
            .path()
            .parent()
            .map_or_else(|| PathBuf::from("drafts"), |parent| parent.join("drafts"));
        Self { directory }
    }

    /// The file a review's draft lives in: a digest of its identity, so the
    /// name is always a safe, bounded file name. The identity itself is stored
    /// inside and checked on reading.
    fn file(&self, source: &ReviewSourceId, review: &ReviewId) -> PathBuf {
        let key = format!("{}\u{1f}{}", source.as_str(), review.as_str());
        let high = digest(key.as_bytes(), 0xcbf2_9ce4_8422_2325);
        let low = digest(key.as_bytes(), 0x8422_2325_cbf2_9ce4);
        self.directory.join(format!("{high:016x}{low:016x}.json"))
    }

    /// The draft saved for a review, or an empty one.
    pub(crate) fn load(&self, source: &ReviewSourceId, review: &ReviewId) -> ReviewDraft {
        self.read(source, review)
            .unwrap_or_else(|| ReviewDraft::new(source.clone(), review.clone()))
    }

    fn read(&self, source: &ReviewSourceId, review: &ReviewId) -> Option<ReviewDraft> {
        let file = std::fs::File::open(self.file(source, review)).ok()?;
        // Bound the read before allocating: a file that grew past the cap is
        // refused even if it looked small a moment ago.
        let mut text = String::new();
        let mut bounded = file.take(MAX_DRAFT_BYTES as u64 + 1);
        bounded.read_to_string(&mut text).ok()?;
        if text.len() > MAX_DRAFT_BYTES {
            return None;
        }
        let document: Document = serde_json::from_str(&text).ok()?;
        if document.version != DRAFT_VERSION
            || document.source != source.as_str()
            || document.review != review.as_str()
        {
            return None;
        }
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
        let mut draft = ReviewDraft::restore(source.clone(), review.clone(), next, findings);
        for (id, placement) in carried {
            let _ = draft.restore_carried(&id, placement);
        }
        // What was chosen for a destination, and the summary being written for
        // it. A destination this build does not know is skipped; a finding
        // that is gone or has no place is not chosen.
        draft.restore_submission(
            document.selections.into_iter().filter_map(|(token, ids)| {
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
        Some(draft)
    }

    /// Replace the saved draft of its review.
    ///
    /// An error means this change was not remembered; the previous draft on
    /// disk is intact, and the session carries on with the draft in memory.
    pub(crate) fn save(&self, draft: &ReviewDraft) -> std::io::Result<()> {
        let text =
            serde_json::to_string_pretty(&Document::of(draft)).map_err(std::io::Error::other)?;
        if text.len() > MAX_DRAFT_BYTES {
            return Err(std::io::Error::other(
                "the draft exceeded its own read bound",
            ));
        }
        replace_atomically(&self.file(draft.source(), draft.review()), text.as_bytes())
    }
}

/// The most characters one unsent reply may hold.
pub(crate) const MAX_REPLY_CHARS: usize = 20_000;

/// The most unsent replies one review keeps.
const MAX_REPLIES: usize = 200;

impl DraftStore {
    /// The file a review's unsent replies live in, beside its draft.
    ///
    /// A reply to someone else's thread is the reviewer's private text until
    /// they confirm posting it, so it is kept with the draft; it is a sibling
    /// file so the findings' own document, and every draft already on disk,
    /// stays exactly as it was.
    fn replies_file(&self, source: &ReviewSourceId, review: &ReviewId) -> PathBuf {
        self.file(source, review).with_extension("replies.json")
    }

    /// The unsent replies saved for a review, by thread identity.
    pub(crate) fn load_replies(
        &self,
        source: &ReviewSourceId,
        review: &ReviewId,
    ) -> BTreeMap<String, String> {
        let read = || -> Option<BTreeMap<String, String>> {
            let file = std::fs::File::open(self.replies_file(source, review)).ok()?;
            let mut text = String::new();
            file.take(MAX_DRAFT_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .ok()?;
            if text.len() > MAX_DRAFT_BYTES {
                return None;
            }
            let document: RepliesDocument = serde_json::from_str(&text).ok()?;
            (document.version == REPLIES_VERSION
                && document.source == source.as_str()
                && document.review == review.as_str())
            .then_some(document.replies)
        };
        read()
            .unwrap_or_default()
            .into_iter()
            .filter(|(thread, text)| {
                !thread.is_empty()
                    && thread.len() <= MAX_FIELD
                    && !text.trim().is_empty()
                    && text.chars().count() <= MAX_REPLY_CHARS
            })
            .take(MAX_REPLIES)
            .collect()
    }

    /// Replace the unsent replies saved for a review. Having none removes the
    /// file.
    pub(crate) fn save_replies(
        &self,
        source: &ReviewSourceId,
        review: &ReviewId,
        replies: &BTreeMap<String, String>,
    ) -> std::io::Result<()> {
        let file = self.replies_file(source, review);
        if replies.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let text = serde_json::to_string_pretty(&RepliesDocument {
            version: REPLIES_VERSION,
            source: source.as_str().to_owned(),
            review: review.as_str().to_owned(),
            replies: replies.clone(),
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

/// The only replies-document version this build writes and understands.
const REPLIES_VERSION: u32 = 1;

/// The on-disk shape of a review's unsent replies.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RepliesDocument {
    version: u32,
    source: String,
    review: String,
    replies: BTreeMap<String, String>,
}

/// FNV-1a over `bytes` from `seed`.
fn digest(bytes: &[u8], seed: u64) -> u64 {
    bytes.iter().fold(seed, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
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
    /// The findings chosen for each destination, by destination token. Absent
    /// in a draft written before findings could be chosen, which is how every
    /// older draft reads.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    selections: BTreeMap<String, Vec<String>>,
    /// The summary being written for each destination.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    summaries: BTreeMap<String, String>,
}

impl Document {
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
            selections: draft
                .saved_selections()
                .map(|(destination, chosen)| {
                    (
                        destination.token().to_owned(),
                        chosen.iter().map(|id| id.as_str().to_owned()).collect(),
                    )
                })
                .collect(),
            summaries: draft
                .saved_summaries()
                .map(|(destination, text)| (destination.token().to_owned(), text.to_owned()))
                .collect(),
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
        Finding::restore(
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
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let replies = BTreeMap::from([("github/1001".to_owned(), "I will fix it.".to_owned())]);
        store
            .save_replies(saved.source(), saved.review(), &replies)
            .unwrap();
        assert_eq!(store.load_replies(saved.source(), saved.review()), replies);
        // The findings' own file is byte-for-byte what it was, and still loads.
        for (path, bytes) in before {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        assert_eq!(store.load(saved.source(), saved.review()), saved);

        // Another review has its own.
        let other = ReviewId::new("another");
        assert!(store.load_replies(saved.source(), &other).is_empty());
        // Clearing the last reply removes the file.
        store
            .save_replies(saved.source(), saved.review(), &BTreeMap::new())
            .unwrap();
        assert!(
            store
                .load_replies(saved.source(), saved.review())
                .is_empty()
        );
    }

    #[test]
    fn a_damaged_replies_file_is_no_replies_not_a_failure() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        let store = store(&dir);
        let replies = BTreeMap::from([("github/1".to_owned(), "x".to_owned())]);
        store
            .save_replies(saved.source(), saved.review(), &replies)
            .unwrap();
        let file = store.replies_file(saved.source(), saved.review());
        for garbage in [&b"{ nope"[..], b"", b"{\"version\":99}"] {
            std::fs::write(&file, garbage).unwrap();
            assert!(
                store
                    .load_replies(saved.source(), saved.review())
                    .is_empty()
            );
        }
    }
    use proofread_review::{
        ChangedFile, Comparison, ComparisonContext, ComparisonId, Content, FileId, FileSide,
        FindingTarget, ReviewId, ReviewSourceId, Side, Snapshot, SnapshotId,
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
        DraftStore::beside(&StateStore::at(dir.path().join("workspace.json")))
    }

    #[test]
    fn a_saved_draft_reads_back_exactly() {
        let dir = TempDir::new().unwrap();
        let saved = draft("main..topic");
        store(&dir).save(&saved).expect("saved");
        let loaded = store(&dir).load(saved.source(), saved.review());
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
        let loaded = store(&dir).load(saved.source(), saved.review());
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
        let loaded = store.load(saved.source(), saved.review());
        assert_eq!(loaded.findings().len(), 3);
        assert!(
            loaded
                .findings()
                .iter()
                .all(|finding| finding.carried().is_none())
        );
    }

    #[test]
    fn what_is_chosen_for_the_forge_and_its_summary_survive_and_older_drafts_choose_nothing() {
        let dir = TempDir::new().unwrap();
        let mut saved = draft("main..topic");
        let first = saved.findings()[0].id().clone();
        let line = saved.findings()[2].id().clone();
        saved.select(Destination::Forge, &first, true).unwrap();
        saved.select(Destination::Forge, &line, true).unwrap();
        saved
            .set_summary(Destination::Forge, "Two things\nto fix.")
            .unwrap();
        let store = store(&dir);
        store.save(&saved).unwrap();
        let loaded = store.load(saved.source(), saved.review());
        assert_eq!(loaded, saved);
        assert!(loaded.is_selected(Destination::Forge, &first));
        assert!(!loaded.is_selected(Destination::Forge, saved.findings()[1].id()));
        assert_eq!(loaded.summary(Destination::Forge), "Two things\nto fix.");

        // A draft with neither key, as every older draft is, loads with
        // nothing chosen and no summary.
        let plain = draft("other");
        store.save(&plain).unwrap();
        let text = std::fs::read_dir(dir.path().join("drafts"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .find(|text| text.contains("\"other\""))
            .unwrap();
        assert!(
            !text.contains("selections") && !text.contains("summaries"),
            "{text}"
        );
        let reread = store.load(plain.source(), plain.review());
        assert!(reread.selected(Destination::Forge).is_empty());
        assert_eq!(reread.summary(Destination::Forge), "");

        // A choice naming a finding the file no longer holds is dropped.
        let mut value: serde_json::Value = serde_json::from_str(
            &std::fs::read_dir(dir.path().join("drafts"))
                .unwrap()
                .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
                .find(|text| text.contains("main..topic"))
                .unwrap(),
        )
        .unwrap();
        value["selections"]["forge"]
            .as_array_mut()
            .unwrap()
            .push("finding-99".into());
        value["selections"]["somewhere-else"] = serde_json::json!(["finding-1"]);
        let path = store.file(saved.source(), saved.review());
        std::fs::write(path, value.to_string()).unwrap();
        let tolerant = store.load(saved.source(), saved.review());
        assert_eq!(tolerant.selected(Destination::Forge).len(), 2);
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
        let loaded = store.load(saved.source(), saved.review());
        assert_eq!(loaded.findings().len(), 3, "no finding is lost");
    }

    #[test]
    fn a_review_with_nothing_saved_has_an_empty_draft() {
        let dir = TempDir::new().unwrap();
        let loaded = store(&dir).load(&ReviewSourceId::new("git/repo"), &ReviewId::new("x"));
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
        assert_eq!(store(&dir).load(first.source(), first.review()), first);
        assert_eq!(store(&dir).load(second.source(), second.review()), second);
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
            let loaded = store.load(saved.source(), saved.review());
            assert!(loaded.findings().is_empty(), "{garbage:?}");
        }
        let huge = vec![b' '; MAX_DRAFT_BYTES + 10];
        std::fs::write(&file, huge).unwrap();
        assert!(
            store
                .load(saved.source(), saved.review())
                .findings()
                .is_empty()
        );
        // The reviewer can keep writing: the next save replaces the bad file.
        store.save(&saved).unwrap();
        assert_eq!(store.load(saved.source(), saved.review()), saved);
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
        assert!(
            store
                .load(saved.source(), saved.review())
                .findings()
                .is_empty()
        );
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
        let loaded = store.load(saved.source(), saved.review());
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
