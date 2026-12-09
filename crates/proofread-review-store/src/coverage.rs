//! The reviewer's marks of each review, kept on this device.
//!
//! Marks are private, device-local state like a draft, and are kept the same
//! way: one file per review (`coverage/<digest>.json`) beside the workspace
//! state, written atomically and read back tolerantly. They live beside the
//! draft rather than inside it so that trouble with one cannot cost the other:
//! a draft file written before coverage existed is untouched and still loads,
//! and a coverage file that cannot be read never takes a finding with it.
//!
//! The coverage mode is a preference of the reviewer, not a property of a
//! review, and is not read here.

use std::path::PathBuf;

use proofread_atomic_file::{read_bounded, replace_atomically};
use proofread_coverage::{
    ChangeIdentity, CoverageSource, Hold, ReviewCoverage, Reviewed, SideIdentity,
};
use proofread_review::{FileId, ReviewKey};
use proofread_review_files::ReviewFiles;
use serde::{Deserialize, Serialize};

/// The only coverage document version this build writes and understands.
const COVERAGE_VERSION: u32 = 1;

/// The most bytes one coverage file may hold, read or written.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// The longest identity, path or token kept for one field.
const MAX_FIELD: usize = 4096;

/// Where this device keeps the reviewer's marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverageStore {
    files: ReviewFiles,
}

impl CoverageStore {
    /// The name of the coverage directory, beside the workspace file: the
    /// layout earlier builds wrote.
    pub const DIRECTORY: &str = "coverage";

    /// The marks kept in `files`. Composition places them in
    /// [`Self::DIRECTORY`] beside the workspace file.
    #[must_use]
    pub fn new(files: ReviewFiles) -> Self {
        Self { files }
    }

    fn file(&self, key: &ReviewKey) -> PathBuf {
        self.files.path(key, "json")
    }

    /// The marks saved for a review, or an empty record.
    #[must_use]
    pub fn load(&self, key: &ReviewKey) -> ReviewCoverage {
        self.read(key)
            .unwrap_or_else(|| ReviewCoverage::new(key.source().clone(), key.review().clone()))
    }

    fn read(&self, key: &ReviewKey) -> Option<ReviewCoverage> {
        let text = read_bounded(&self.file(key), MAX_BYTES)?;
        let document: Document = serde_json::from_str(&text).ok()?;
        if document.version != COVERAGE_VERSION
            || document.source != key.source().as_str()
            || document.review != key.review().as_str()
        {
            return None;
        }
        let marks = document
            .marks
            .into_iter()
            .filter_map(|value| {
                serde_json::from_value::<MarkField>(value)
                    .ok()
                    .and_then(MarkField::into_mark)
            })
            .collect();
        let mut record = ReviewCoverage::restore(key.source().clone(), key.review().clone(), marks);
        record.restore_holds(
            document
                .holds
                .into_iter()
                .filter_map(|value| {
                    serde_json::from_value::<HoldField>(value)
                        .ok()
                        .and_then(HoldField::into_hold)
                })
                .collect(),
        );
        Some(record)
    }

    /// Replace the saved record of its review. An error means this change was
    /// not remembered; the previous file is intact.
    pub fn save(&self, record: &ReviewCoverage) -> std::io::Result<()> {
        let document = Document {
            version: COVERAGE_VERSION,
            source: record.source().as_str().to_owned(),
            review: record.review().as_str().to_owned(),
            marks: record
                .marks()
                .iter()
                .filter_map(|mark| serde_json::to_value(MarkField::of(mark)).ok())
                .collect(),
            holds: record
                .holds()
                .iter()
                .filter_map(|hold| serde_json::to_value(HoldField::of(hold)).ok())
                .collect(),
        };
        let text = serde_json::to_string_pretty(&document).map_err(std::io::Error::other)?;
        if text.len() > MAX_BYTES {
            return Err(std::io::Error::other(
                "the coverage exceeded its own read bound",
            ));
        }
        replace_atomically(&self.file(&record.key()), text.as_bytes())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    source: String,
    review: String,
    /// Parsed one by one, so one bad mark is dropped alone.
    marks: Vec<serde_json::Value>,
    /// Changes the reviewer unreviewed, which analyzers may not mark. Absent
    /// in a file written before holds existed, which is how every older file
    /// reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    holds: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HoldField {
    file: String,
    at: u64,
    before: Option<SideField>,
    after: Option<SideField>,
}

impl HoldField {
    fn of(hold: &Hold) -> Self {
        let side = |side: &SideIdentity| SideField {
            path: side.path().to_owned(),
            content: side.content().to_owned(),
            mode: side.mode().map(str::to_owned),
        };
        Self {
            file: hold.file().as_str().to_owned(),
            at: hold.at(),
            before: hold.change().before().map(side),
            after: hold.change().after().map(side),
        }
    }

    fn into_hold(self) -> Option<Hold> {
        // A hold has the shape of a mark's change, so it is read the same way.
        let mark = MarkField {
            file: self.file,
            by: CoverageSource::Reviewer.token(),
            at: self.at,
            before: self.before,
            after: self.after,
        }
        .into_mark()?;
        Some(Hold::restore(
            mark.file().clone(),
            mark.change().clone(),
            mark.at(),
        ))
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MarkField {
    file: String,
    by: String,
    at: u64,
    before: Option<SideField>,
    after: Option<SideField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SideField {
    path: String,
    content: String,
    mode: Option<String>,
}

impl MarkField {
    fn of(mark: &Reviewed) -> Self {
        let side = |side: &SideIdentity| SideField {
            path: side.path().to_owned(),
            content: side.content().to_owned(),
            mode: side.mode().map(str::to_owned),
        };
        Self {
            file: mark.file().as_str().to_owned(),
            by: mark.source().token(),
            at: mark.at(),
            before: mark.change().before().map(side),
            after: mark.change().after().map(side),
        }
    }

    fn into_mark(self) -> Option<Reviewed> {
        let bounded = |value: &str| value.len() <= MAX_FIELD;
        let side = |field: Option<SideField>| -> Option<Option<SideIdentity>> {
            match field {
                None => Some(None),
                Some(field)
                    if bounded(&field.path)
                        && bounded(&field.content)
                        && field.mode.as_deref().is_none_or(bounded) =>
                {
                    Some(Some(SideIdentity::new(
                        field.path,
                        field.content,
                        field.mode,
                    )))
                }
                Some(_) => None,
            }
        };
        if self.file.is_empty() || !bounded(&self.file) {
            return None;
        }
        let source = CoverageSource::from_token(&self.by)?;
        let before = side(self.before)?;
        let after = side(self.after)?;
        if before.is_none() && after.is_none() {
            return None;
        }
        Some(Reviewed::restore(
            FileId::new(self.file),
            ChangeIdentity::new(before, after),
            source,
            self.at,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_coverage::CoverageMode;
    use proofread_review::{ChangedFile, Content, FileSide, ReviewId, ReviewSourceId};
    use tempfile::TempDir;

    fn store(dir: &TempDir) -> CoverageStore {
        CoverageStore::new(ReviewFiles::in_directory(dir.path().join("coverage")))
    }

    fn record(review: &str) -> ReviewCoverage {
        let file = ChangedFile::new(
            FileId::new("a.txt"),
            FileSide::present("old.txt", Content::text("a\n")),
            FileSide::present("a.txt", Content::text("b\n")),
        );
        let gone = ChangedFile::new(
            FileId::new("gone.txt"),
            FileSide::present("gone.txt", Content::text("x\n")),
            FileSide::Missing,
        );
        let mut record =
            ReviewCoverage::new(ReviewSourceId::new("git/repo"), ReviewId::new(review));
        for (changed, source, at) in [
            (file, CoverageSource::Reviewer, 1_700_000_000),
            (gone, CoverageSource::Automatic, 1_700_000_100),
        ] {
            record
                .mark(
                    CoverageMode::Manual,
                    changed.id().clone(),
                    ChangeIdentity::of(&changed),
                    source,
                    at,
                )
                .unwrap();
        }
        record
    }

    #[test]
    fn saved_marks_read_back_exactly() {
        let dir = TempDir::new().unwrap();
        let saved = record("main..topic");
        store(&dir).save(&saved).unwrap();
        assert_eq!(store(&dir).load(&saved.key()), saved);
    }

    #[test]
    fn a_hold_is_kept_beside_the_marks_and_a_file_without_holds_loads() {
        let dir = TempDir::new().unwrap();
        let mut saved = record("main..topic");
        let reviewed = saved.marks()[0].clone();
        saved
            .unmark_by_reviewer(
                CoverageMode::Manual,
                reviewed.file(),
                reviewed.change(),
                1_700_000_500,
            )
            .unwrap();
        assert_eq!(saved.holds().len(), 1);
        store(&dir).save(&saved).unwrap();
        let loaded = store(&dir).load(&saved.key());
        assert_eq!(loaded, saved);
        assert!(loaded.is_held(reviewed.file(), reviewed.change()));
        // Nothing held: the key is not written, so an older reader's file is
        // byte-compatible, and a file without it loads with no holds.
        let mut none = loaded.clone();
        none.allow(reviewed.file(), reviewed.change());
        store(&dir).save(&none).unwrap();
        let text = std::fs::read_dir(dir.path().join("coverage"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<String>();
        assert!(!text.contains("\"holds\""), "{text}");
        assert!(store(&dir).load(&none.key()).holds().is_empty());
    }

    #[test]
    fn marks_of_separate_reviews_are_kept_apart() {
        let dir = TempDir::new().unwrap();
        let first = record("main..one");
        let second =
            ReviewCoverage::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        store(&dir).save(&first).unwrap();
        store(&dir).save(&second).unwrap();
        assert_eq!(store(&dir).load(&first.key()), first);
        assert!(store(&dir).load(&second.key()).marks().is_empty());
    }

    #[test]
    fn a_corrupt_or_foreign_file_is_no_marks_and_one_bad_mark_costs_only_itself() {
        let dir = TempDir::new().unwrap();
        let saved = record("main..topic");
        let store = store(&dir);
        store.save(&saved).unwrap();
        let file = std::fs::read_dir(dir.path().join("coverage"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let good = std::fs::read_to_string(&file).unwrap();
        for garbage in ["{ nope", "", "{\"version\":99}"] {
            std::fs::write(&file, garbage).unwrap();
            assert!(store.load(&saved.key()).marks().is_empty());
        }
        std::fs::write(&file, good.replace("main..topic", "main..other")).unwrap();
        assert!(store.load(&saved.key()).marks().is_empty());
        std::fs::write(
            &file,
            good.replace("\"reviewer\"", "\"somebody-new\"")
                .replace("\"automatic\"", "\"somebody-new\""),
        )
        .unwrap();
        assert!(store.load(&saved.key()).marks().is_empty());
        let one_bad = good.replacen("\"reviewer\"", "\"somebody-new\"", 1);
        std::fs::write(&file, one_bad).unwrap();
        let kept = store.load(&saved.key());
        assert_eq!(kept.marks().len(), 1);
        assert_eq!(
            *kept.marks()[0].source(),
            CoverageSource::Automatic,
            "the mark of a source this build knows survives a neighbour it does not"
        );
    }

    /// The file a review lives in is a promise to earlier builds: a changed
    /// digest or name would orphan what is already on disk.
    #[test]
    fn a_reviews_file_keeps_the_name_earlier_builds_gave_it() {
        let store = CoverageStore::new(ReviewFiles::in_directory("/state/coverage"));
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        assert_eq!(
            store.file(&key),
            PathBuf::from("/state/coverage/989beb5857cfc30ecc2f4bef0619dec3.json")
        );
    }

    /// A file an earlier build wrote, at the name it gave it: the bytes and
    /// the 32-hex name were captured from that build, not from this writer.
    #[test]
    fn a_file_written_by_an_earlier_build_is_read_at_its_literal_name() {
        let dir = TempDir::new().unwrap();
        let coverage = dir.path().join("coverage");
        std::fs::create_dir_all(&coverage).unwrap();
        std::fs::write(
            coverage.join("989beb5857cfc30ecc2f4bef0619dec3.json"),
            r#"{
  "version": 1,
  "source": "git/repo",
  "review": "main..two",
  "marks": [
    {
      "file": "a.txt",
      "by": "reviewer",
      "at": 1700000000,
      "before": {
        "path": "old.txt",
        "content": "text:2:089bdc07b544e7b234d9b0cb03aeef4f",
        "mode": null
      },
      "after": {
        "path": "a.txt",
        "content": "text:2:08a61e07b54dac5d34dd26cb03b1eda8",
        "mode": null
      }
    }
  ],
  "holds": [
    {
      "file": "c.txt",
      "at": 1700000100,
      "before": null,
      "after": {
        "path": "c.txt",
        "content": "text:2:08a61e07b54dac5d34dd26cb03b1eda8",
        "mode": null
      }
    }
  ]
}"#,
        )
        .unwrap();
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        let loaded = store(&dir).load(&key);
        assert_eq!(loaded.marks().len(), 1);
        let mark = &loaded.marks()[0];
        assert_eq!(mark.file().as_str(), "a.txt");
        assert_eq!(*mark.source(), CoverageSource::Reviewer);
        assert_eq!(mark.at(), 1_700_000_000);
        let changed = ChangedFile::new(
            FileId::new("a.txt"),
            FileSide::present("old.txt", Content::text("a\n")),
            FileSide::present("a.txt", Content::text("b\n")),
        );
        assert_eq!(*mark.change(), ChangeIdentity::of(&changed));
        assert_eq!(loaded.holds().len(), 1);
        let hold = &loaded.holds()[0];
        assert_eq!(hold.file().as_str(), "c.txt");
        assert_eq!(hold.at(), 1_700_000_100);
    }
}
