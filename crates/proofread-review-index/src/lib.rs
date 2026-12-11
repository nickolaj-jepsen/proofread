//! The reviews this device holds work for, and how to open each again.
//!
//! A draft or a coverage file says what the reviewer did in a review, not what
//! the review is, so neither can be opened from. Each review that was on screen
//! keeps one small record beside them (`reviews/<digest>.json`): the pinned
//! revisions and the checkout it was read in, which are what the workspace file
//! keeps for the one review a restart reopens, and when and how far the reviewer
//! got. The switcher and the sidebar list these records, most recently touched
//! first, and open any of them as a restart would.
//!
//! Like every other file here it is written atomically and read tolerantly: a
//! file that cannot be read is a review that is not listed, never a failed
//! start, and it never costs a draft or a mark.
//!
//! Nothing here resolves where the application keeps its state, nor reads a
//! draft or a mark as the review store does: composition hands down the three
//! directories, and the drafts and coverage files are only read for the keys
//! and revisions they name. What a review is called on screen stays with the
//! window.

use std::path::PathBuf;

use proofread_atomic_file::{read_bounded, replace_atomically};
use proofread_comparison::BranchComparisonMode;
use proofread_review_files::ReviewFiles;
use proofread_review_id::{ReviewId, ReviewKey, ReviewSourceId, branch_draft_key};
use proofread_workspace_store::{
    ReviewField, SavedBranch, SavedPlace, SavedPullRequest, SavedReview, SavedRevision,
    SavedSubject,
};
use serde::{Deserialize, Serialize};

/// The only document version this build writes and understands.
const INDEX_VERSION: u32 = 1;

/// The most bytes one record may hold, read or written.
const MAX_BYTES: usize = 256 * 1024;

/// How far through the files of a review the reviewer is, as the app says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Covered {
    pub reviewed: usize,
    pub files: usize,
    /// The total in the words the files list uses ("1 of 2 files reviewed").
    pub phrase: String,
}

/// One review this device holds work for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownReview {
    /// What the review is: the thing that is opened again, at its pinned
    /// revisions and where the reviewer was.
    pub review: SavedReview,
    /// The checkout it was read in. A pull request read without a clone has none.
    pub worktree: Option<PathBuf>,
    /// The host the checkout is on, when it is not this machine: then
    /// `worktree` is a path there, and is never opened here.
    pub host: Option<String>,
    /// When the review last changed, in seconds since the Unix epoch.
    pub touched: i64,
    /// Whether it has a finding or a mark: what makes it a review in progress.
    pub work: bool,
    /// How many of its findings were not sent.
    pub unsent: usize,
    /// Whether anything of it was sent to its forge.
    pub sent: bool,
    pub covered: Option<Covered>,
    /// Why the review cannot be opened again, when what its files carry does
    /// not say how. Only a review found from a draft or coverage file written
    /// before records existed can be one; the review is still listed.
    pub unopenable: Option<String>,
}

impl KnownReview {
    /// The key the review's draft and coverage are kept under.
    #[must_use]
    pub fn key_of(review: &SavedReview) -> ReviewKey {
        match review.subject() {
            SavedSubject::Branch(branch) => branch_draft_key(
                &branch.repository,
                branch.target.name(),
                branch.feature.name(),
            ),
            SavedSubject::PullRequest(pull) => ReviewKey::new(
                ReviewSourceId::new(pull.draft_source.clone()),
                ReviewId::new(pull.draft_review.clone()),
            ),
        }
    }

    #[must_use]
    pub fn key(&self) -> ReviewKey {
        Self::key_of(&self.review)
    }
}

/// Where this device keeps the records of the reviews it holds work for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewIndex {
    files: ReviewFiles,
    drafts: ReviewFiles,
    coverage: ReviewFiles,
}

impl ReviewIndex {
    /// The name of the records' directory, beside the workspace file: the
    /// layout earlier builds wrote.
    pub const DIRECTORY: &str = "reviews";

    /// The records kept in `files`, and the reviews named by the drafts in
    /// `drafts` and the coverage files in `coverage`. Composition places them
    /// side by side beside the workspace file ([`Self::DIRECTORY`] and the
    /// review store's directories), so a host that supplies no state keeps
    /// none of them.
    #[must_use]
    pub fn new(files: ReviewFiles, drafts: ReviewFiles, coverage: ReviewFiles) -> Self {
        Self {
            files,
            drafts,
            coverage,
        }
    }

    /// Replace the record of its review. An error means this change was not
    /// remembered; the previous record is intact.
    pub fn save(&self, known: &KnownReview) -> std::io::Result<()> {
        let document = Document {
            version: INDEX_VERSION,
            review: ReviewField::of(&known.review),
            worktree: known
                .worktree
                .as_ref()
                .and_then(|path| path.to_str().map(str::to_owned)),
            host: known.host.clone(),
            touched: known.touched,
            work: known.work,
            unsent: known.unsent,
            sent: known.sent,
            reviewed: known.covered.as_ref().map(|covered| covered.reviewed),
            files: known.covered.as_ref().map(|covered| covered.files),
            coverage: known.covered.as_ref().map(|covered| covered.phrase.clone()),
        };
        let text = serde_json::to_string_pretty(&document).map_err(std::io::Error::other)?;
        if text.len() > MAX_BYTES {
            return Err(std::io::Error::other(
                "the review record exceeded its own read bound",
            ));
        }
        replace_atomically(&self.files.path(&known.key(), "json"), text.as_bytes())
    }

    /// Every review on this device with work in it, most recently touched
    /// first: those with a record, and those that only have a draft or a
    /// coverage file, from before records were kept. Reviews touched at the
    /// same moment keep the order they were found in; the window breaks those
    /// ties by what it calls each review.
    #[must_use]
    pub fn all(&self) -> Vec<KnownReview> {
        let mut known: Vec<KnownReview> = self
            .files
            .entries()
            .into_iter()
            .filter_map(|path| read(&path))
            .collect();
        let recorded: Vec<ReviewKey> = known.iter().map(KnownReview::key).collect();
        known.extend(
            self.found()
                .into_iter()
                .filter(|review| !recorded.contains(&review.key())),
        );
        known.sort_by_key(|review| std::cmp::Reverse(review.touched));
        known
    }
}

/// What a draft or a coverage file says about the review it belongs to.
#[derive(Default)]
struct Found {
    /// The newest modification of either file, in seconds since the Unix epoch.
    touched: i64,
    /// Whether a finding or a mark is in it.
    work: bool,
    /// The revisions the newest finding was written against: its target's and
    /// its feature's (a pull request's base and head).
    revisions: Option<(String, String)>,
}

/// The keys a draft or a coverage file is read for, whatever else it holds.
#[derive(Deserialize)]
struct Seen {
    source: String,
    review: String,
    #[serde(default)]
    findings: Vec<serde_json::Value>,
    #[serde(default)]
    marks: Vec<serde_json::Value>,
}

impl ReviewIndex {
    /// The reviews the drafts and the coverage files name, whether or not a
    /// record says how to open them.
    fn found(&self) -> Vec<KnownReview> {
        let mut found: std::collections::BTreeMap<(String, String), Found> =
            std::collections::BTreeMap::new();
        for files in [&self.drafts, &self.coverage] {
            for path in files.entries() {
                let Some((seen, touched)) = read_seen(&path) else {
                    continue;
                };
                let key = ReviewKey::new(
                    ReviewSourceId::new(seen.source.clone()),
                    ReviewId::new(seen.review.clone()),
                );
                // Only the file a key's own name leads to belongs to it: a
                // sibling of a draft (its replies) is not a second review.
                if files.path(&key, "json") != path {
                    continue;
                }
                let entry = found.entry((seen.source, seen.review)).or_default();
                entry.touched = entry.touched.max(touched);
                entry.work |= !seen.findings.is_empty() || !seen.marks.is_empty();
                if let Some(revisions) = seen.findings.last().and_then(revisions_of) {
                    entry.revisions = Some(revisions);
                }
            }
        }
        found
            .into_iter()
            .filter(|(_, found)| found.work)
            .filter_map(|((source, review), found)| derive(&source, &review, found))
            .collect()
    }
}

fn read_seen(path: &std::path::Path) -> Option<(Seen, i64)> {
    const MAX_FOUND_BYTES: usize = 8 * 1024 * 1024;
    let touched = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|age| i64::try_from(age.as_secs()).ok())?;
    let text = read_bounded(path, MAX_FOUND_BYTES)?;
    Some((serde_json::from_str(&text).ok()?, touched))
}

fn revisions_of(finding: &serde_json::Value) -> Option<(String, String)> {
    let against = finding.get("against")?;
    let revision = |name: &str| {
        against
            .get(name)?
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    Some((revision("base")?, revision("head")?))
}

/// Stands where a revision the files do not carry would be. The review that
/// has it is never opened.
const NOT_KEPT: &str = "unknown";

/// A review as far as its draft or coverage file lets it be known: named by its
/// identity, with no title and no coverage total, and listed with the reason
/// when the files do not say how to open it.
fn derive(source: &str, review: &str, found: Found) -> Option<KnownReview> {
    let (base, head) = found
        .revisions
        .clone()
        .unwrap_or_else(|| (NOT_KEPT.to_owned(), NOT_KEPT.to_owned()));
    let branch = source.strip_prefix("git/").and_then(|repository| {
        let names = review.strip_prefix("git/branch/")?;
        let (target, feature) = names.split_once("..")?;
        Some((repository, target, feature))
    });
    let (subject, worktree, unopenable) = match branch {
        // A repository on another host is opened again from its record, which
        // names the host; a path found in its draft is a path there, and is
        // never looked for on this machine.
        Some((repository, target, feature)) if repository.starts_with("ssh://") => (
            SavedSubject::Branch(SavedBranch {
                repository: repository.to_owned(),
                target: SavedRevision::new(target, base),
                feature: SavedRevision::new(feature, head),
                mode: BranchComparisonMode::MergeBase,
                on: None,
                shape: None,
                facts: None,
            }),
            None,
            Some("the host it was read on is not recorded".to_owned()),
        ),
        Some((repository, target, feature)) => {
            // The repository is the shared git directory, and a checkout is
            // the directory that holds it.
            let git = std::path::Path::new(repository);
            let checkout = git
                .file_name()
                .is_some_and(|name| name == ".git")
                .then(|| git.parent())
                .flatten()
                .map(std::path::Path::to_path_buf);
            let unopenable = if found.revisions.is_none() {
                Some(
                    "its draft has no finding to say which revisions it was read at"
                        .to_owned(),
                )
            } else {
                match &checkout {
                    None => Some("the checkout it was read in is not recorded".to_owned()),
                    Some(path) if !path.is_dir() => Some(format!(
                        "its checkout, {}, is not on this device any more",
                        path.display()
                    )),
                    Some(_) => None,
                }
            };
            (
                SavedSubject::Branch(SavedBranch {
                    repository: repository.to_owned(),
                    target: SavedRevision::new(target, base),
                    feature: SavedRevision::new(feature, head),
                    mode: BranchComparisonMode::MergeBase,
                    on: None,
                    shape: None,
                    facts: None,
                }),
                checkout.filter(|path| path.is_dir()),
                unopenable,
            )
        }
        None => (
            SavedSubject::PullRequest(SavedPullRequest {
                provider: source.to_owned(),
                address: review.to_owned(),
                title: review.to_owned(),
                base,
                head,
                draft_source: source.to_owned(),
                draft_review: review.to_owned(),
            }),
            None,
            Some(
                "a pull request is opened again from its address, which its draft does not                  keep"
                    .to_owned(),
            ),
        ),
    };
    Some(KnownReview {
        review: SavedReview::new(subject, SavedPlace::default())?,
        worktree,
        host: None,
        touched: found.touched,
        work: true,
        unsent: 0,
        sent: false,
        covered: None,
        unopenable,
    })
}

fn read(path: &std::path::Path) -> Option<KnownReview> {
    let text = read_bounded(path, MAX_BYTES)?;
    let document: Document = serde_json::from_str(&text).ok()?;
    if document.version != INDEX_VERSION {
        return None;
    }
    let review = document.review.into_review()?;
    let covered = match (document.reviewed, document.files, document.coverage) {
        (Some(reviewed), Some(files), Some(phrase)) => Some(Covered {
            reviewed,
            files,
            phrase,
        }),
        _ => None,
    };
    Some(KnownReview {
        review,
        worktree: document
            .worktree
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
        host: document
            .host
            .filter(|host| !host.is_empty() && host.len() <= 255),
        touched: document.touched,
        work: document.work,
        unsent: document.unsent,
        sent: document.sent,
        covered,
        unopenable: None,
    })
}

/// The on-disk shape: a private wire format; [`KnownReview`] is the model.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    review: ReviewField,
    #[serde(default)]
    worktree: Option<String>,
    /// Present only for a checkout on another host. A record without it is the
    /// record earlier builds wrote, byte for byte; a build that does not know
    /// the field skips the record rather than open a remote path as a local one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    touched: i64,
    #[serde(default)]
    work: bool,
    #[serde(default)]
    unsent: usize,
    #[serde(default)]
    sent: bool,
    #[serde(default)]
    reviewed: Option<usize>,
    #[serde(default)]
    files: Option<usize>,
    #[serde(default)]
    coverage: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn index(directory: &TempDir) -> ReviewIndex {
        ReviewIndex::new(
            ReviewFiles::in_directory(directory.path().join("reviews")),
            ReviewFiles::in_directory(directory.path().join("drafts")),
            ReviewFiles::in_directory(directory.path().join("coverage")),
        )
    }

    fn branch(feature: &str) -> SavedReview {
        SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                repository: "/work/project/.git".to_owned(),
                target: SavedRevision::new("main", "1111111111111111111111111111111111111111"),
                feature: SavedRevision::new(feature, "2222222222222222222222222222222222222222"),
                mode: BranchComparisonMode::MergeBase,
                on: None,
                shape: None,
                facts: None,
            }),
            SavedPlace::default(),
        )
        .expect("a review")
    }

    fn known(feature: &str, touched: i64) -> KnownReview {
        KnownReview {
            review: branch(feature),
            worktree: Some(PathBuf::from("/work/project")),
            host: None,
            touched,
            work: true,
            unsent: 1,
            sent: false,
            covered: Some(Covered {
                reviewed: 1,
                files: 2,
                phrase: "1 of 2 files reviewed".to_owned(),
            }),
            unopenable: None,
        }
    }

    #[test]
    fn records_come_back_most_recently_touched_first() {
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        index.save(&known("older", 10)).expect("save");
        index.save(&known("newer", 20)).expect("save");
        assert_eq!(index.all(), vec![known("newer", 20), known("older", 10)]);
    }

    /// The branch a commit was chosen on is part of its record, and choosing
    /// the same commit on another branch is still the one review.
    #[test]
    fn a_record_keeps_the_branch_a_commit_was_chosen_on() {
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        let on = |name: &str| {
            let mut record = known("topic", 10);
            let SavedSubject::Branch(branch) = record.review.subject().clone() else {
                unreachable!("a branch review");
            };
            record.review = SavedReview::new(
                SavedSubject::Branch(SavedBranch {
                    on: Some(name.to_owned()),
                    ..branch
                }),
                SavedPlace::default(),
            )
            .expect("a review");
            record
        };
        index.save(&on("agent/foo")).expect("save");
        assert_eq!(index.all(), vec![on("agent/foo")]);
        index.save(&on("agent/bar")).expect("save");
        assert_eq!(index.all(), vec![on("agent/bar")]);
    }

    /// How a review was started and what its commits are come back with the
    /// record, and a record written without them lists the review as before.
    #[test]
    fn a_record_keeps_the_kind_and_the_facts_of_its_review() {
        use proofread_comparison::{ReviewFacts, ReviewPreset, ReviewShape};
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        let mut record = known("topic", 10);
        let SavedSubject::Branch(branch) = record.review.subject().clone() else {
            unreachable!("a branch review");
        };
        record.review = SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                shape: Some(ReviewShape {
                    preset: ReviewPreset::Range,
                    oldest: Some("3".repeat(40)),
                    reviewed_on: None,
                }),
                facts: Some(ReviewFacts {
                    subject: Some("feat: add parser".to_owned()),
                    author: Some("Claude".to_owned()),
                    newest_seconds: Some(200),
                    oldest_seconds: Some(100),
                    count: Some(3),
                    authors: Some(1),
                }),
                ..branch
            }),
            SavedPlace::default(),
        )
        .expect("a review");
        index.save(&record).expect("save");
        assert_eq!(index.all(), vec![record]);
    }

    #[test]
    fn saving_a_review_again_replaces_its_record() {
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        index.save(&known("topic", 10)).expect("save");
        index.save(&known("topic", 30)).expect("save");
        assert_eq!(index.all(), vec![known("topic", 30)]);
    }

    #[test]
    fn an_unreadable_record_is_a_review_that_is_not_listed() {
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        index.save(&known("topic", 10)).expect("save");
        let stray = directory.path().join("reviews/.stray.tmp");
        std::fs::write(&stray, b"{").expect("a torn temporary file");
        std::fs::write(directory.path().join("reviews/broken.json"), b"{ not json")
            .expect("a damaged record");
        assert_eq!(index.all(), vec![known("topic", 10)]);
    }

    /// A branch review's record and a pull request's, byte for byte and at
    /// the names the build before this crate wrote them under.
    const BRANCH_RECORD: (&str, &str) = (
        "c21a3f4c44386294a4af1935a37cb6cf.json",
        r#"{
  "version": 1,
  "review": {
    "branch": {
      "repository": "/work/project/.git",
      "target": {
        "name": "main",
        "id": "1111111111111111111111111111111111111111"
      },
      "feature": {
        "name": "topic",
        "id": "2222222222222222222222222222222222222222"
      },
      "mode": "merge-base"
    },
    "place": {
      "file": null,
      "path": null,
      "change": 0
    }
  },
  "worktree": "/work/project",
  "touched": 1765000000,
  "work": true,
  "reviewed": 1,
  "files": 2,
  "coverage": "1 of 2 files reviewed"
}"#,
    );
    const PULL_REQUEST_RECORD: (&str, &str) = (
        "839586c5e5d796495952678fe2d77298.json",
        r#"{
  "version": 1,
  "review": {
    "pull_request": {
      "provider": "github",
      "address": "https://github.com/octo/proofread/pull/12",
      "title": "Add the reader",
      "base": "b",
      "head": "h",
      "draft_source": "github/octo/proofread",
      "draft_review": "12"
    },
    "place": {
      "file": null,
      "path": null,
      "change": 0
    }
  },
  "worktree": null,
  "touched": 1765000100,
  "work": false,
  "reviewed": null,
  "files": null,
  "coverage": null
}"#,
    );

    #[test]
    fn records_written_before_the_index_moved_still_load() {
        let directory = TempDir::new().expect("a directory");
        let reviews = directory.path().join("reviews");
        std::fs::create_dir_all(&reviews).expect("the records' directory");
        for (name, bytes) in [BRANCH_RECORD, PULL_REQUEST_RECORD] {
            std::fs::write(reviews.join(name), bytes).expect("an earlier record");
        }
        let pull_request = KnownReview {
            review: SavedReview::new(
                SavedSubject::PullRequest(SavedPullRequest {
                    provider: "github".to_owned(),
                    address: "https://github.com/octo/proofread/pull/12".to_owned(),
                    title: "Add the reader".to_owned(),
                    base: "b".to_owned(),
                    head: "h".to_owned(),
                    draft_source: "github/octo/proofread".to_owned(),
                    draft_review: "12".to_owned(),
                }),
                SavedPlace::default(),
            )
            .expect("a review"),
            worktree: None,
            host: None,
            touched: 1_765_000_100,
            work: false,
            unsent: 0,
            sent: false,
            covered: None,
            unopenable: None,
        };
        // A record from before what was sent was kept has nothing unsent and
        // nothing sent.
        let mut branch = known("topic", 1_765_000_000);
        branch.unsent = 0;
        let listed = index(&directory).all();
        assert_eq!(listed, vec![pull_request, branch]);

        // Written again, each record is the same bytes under the same name,
        // with what was sent after `work`.
        let rewritten = TempDir::new().expect("a directory");
        for known in &listed {
            index(&rewritten).save(known).expect("save");
        }
        for (name, bytes) in [BRANCH_RECORD, PULL_REQUEST_RECORD] {
            let mut lines: Vec<&str> = bytes.lines().collect();
            let work = lines
                .iter()
                .position(|line| line.starts_with("  \"work\":"))
                .expect("the earlier record says whether it holds work");
            lines.splice(
                work + 1..work + 1,
                ["  \"unsent\": 0,", "  \"sent\": false,"],
            );
            assert_eq!(
                std::fs::read_to_string(rewritten.path().join("reviews").join(name))
                    .expect("the record under its earlier name"),
                lines.join("\n")
            );
        }
    }

    /// A draft the build before review records wrote, byte for byte at its
    /// name: a finding on `topic into main` of a checkout no longer here.
    const DRAFT: (&str, &str) = (
        "c21a3f4c44386294a4af1935a37cb6cf.json",
        r#"{
  "version": 1,
  "source": "git//work/project/.git",
  "review": "git/branch/main..topic",
  "next": 2,
  "findings": [
    {
      "against": {
        "base": "1111111111111111111111111111111111111111",
        "comparison": "c",
        "head": "2222222222222222222222222222222222222222",
        "modified": "bbb",
        "original": "aaa"
      },
      "id": "finding-1",
      "target": {
        "kind": "comparison"
      },
      "text": "Rename this."
    }
  ]
}"#,
    );

    #[test]
    fn a_draft_written_before_records_existed_is_listed_as_its_review() {
        let directory = TempDir::new().expect("a directory");
        let drafts = directory.path().join("drafts");
        std::fs::create_dir_all(&drafts).expect("the drafts' directory");
        let (name, bytes) = DRAFT;
        std::fs::write(drafts.join(name), bytes).expect("an earlier draft");
        std::fs::File::options()
            .write(true)
            .open(drafts.join(name))
            .and_then(|file| {
                file.set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_765_000_000),
                )
            })
            .expect("the draft's time");
        assert!(!directory.path().join("reviews").exists(), "no record");

        let mut expected = known("topic", 1_765_000_000);
        expected.worktree = None;
        expected.unsent = 0;
        expected.covered = None;
        expected.unopenable =
            Some("its checkout, /work/project, is not on this device any more".to_owned());
        assert_eq!(index(&directory).all(), vec![expected]);
    }

    /// A review on another host keeps the host beside its path, and a record
    /// of a local one has no new field.
    #[test]
    fn a_review_on_another_host_keeps_its_host_and_a_local_record_does_not() {
        let directory = TempDir::new().expect("a directory");
        let index = index(&directory);
        let mut remote = known("topic", 10);
        remote.review = SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                repository: "ssh://dev/srv/app/.git".to_owned(),
                target: SavedRevision::new("main", "1111111111111111111111111111111111111111"),
                feature: SavedRevision::new("topic", "2222222222222222222222222222222222222222"),
                mode: BranchComparisonMode::MergeBase,
                on: None,
                shape: None,
                facts: None,
            }),
            SavedPlace::default(),
        )
        .expect("a review");
        remote.worktree = Some(PathBuf::from("/srv/app"));
        remote.host = Some("dev".to_owned());
        index.save(&remote).expect("save");
        index.save(&known("local", 5)).expect("save");
        assert_eq!(index.all(), vec![remote, known("local", 5)]);
        for entry in std::fs::read_dir(directory.path().join("reviews")).expect("records") {
            let text = std::fs::read_to_string(entry.expect("a record").path()).expect("text");
            assert_eq!(text.contains("\"host\""), text.contains("ssh://"), "{text}");
        }
    }

    /// A draft of a repository on another host never has its path looked for
    /// on this machine, whatever that path is here.
    #[test]
    fn a_draft_on_another_host_is_never_probed_as_a_local_checkout() {
        let found = Found {
            touched: 1,
            work: true,
            revisions: Some(("a".to_owned(), "b".to_owned())),
        };
        let review = derive("git/ssh://dev/tmp/.git", "git/branch/main..topic", found)
            .expect("the review is still listed");
        assert_eq!(review.worktree, None);
        assert_eq!(review.host, None);
        let reason = review.unopenable.expect("it cannot be opened from a draft");
        assert_eq!(reason, "the host it was read on is not recorded");
    }
}
