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

use std::io::Read as _;
use std::path::PathBuf;

use proofread_review::ReviewKey;
use serde::{Deserialize, Serialize};

use crate::findings::branch_draft_key;
use crate::review_files::{self, ReviewFiles};
use crate::state::{ReviewField, SavedReview, SavedSubject, StateStore};
use proofread_atomic_file::replace_atomically;
use proofread_review_store::DraftStore;

/// The only document version this build writes and understands.
const INDEX_VERSION: u32 = 1;

/// The most bytes one record may hold, read or written.
const MAX_BYTES: usize = 256 * 1024;

/// How far through the files of a review the reviewer is, as the app says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Covered {
    pub(crate) reviewed: usize,
    pub(crate) files: usize,
    /// The total in the words the files list uses ("1 of 2 files reviewed").
    pub(crate) phrase: String,
}

/// One review this device holds work for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KnownReview {
    /// What the review is: the thing that is opened again, at its pinned
    /// revisions and where the reviewer was.
    pub(crate) review: SavedReview,
    /// The checkout it was read in. A pull request read without a clone has none.
    pub(crate) worktree: Option<PathBuf>,
    /// When the review last changed, in seconds since the Unix epoch.
    pub(crate) touched: i64,
    /// Whether it has a finding or a mark: what makes it a review in progress.
    pub(crate) work: bool,
    pub(crate) covered: Option<Covered>,
    /// Why the review cannot be opened again, when what its files carry does
    /// not say how. Only a review found from a draft or coverage file written
    /// before records existed can be one; the review is still listed.
    pub(crate) unopenable: Option<String>,
}

impl KnownReview {
    /// The key the review's draft and coverage are kept under.
    pub(crate) fn key_of(review: &SavedReview) -> ReviewKey {
        match review.subject() {
            SavedSubject::Branch(branch) => branch_draft_key(
                &branch.repository,
                branch.target.name(),
                branch.feature.name(),
            ),
            SavedSubject::PullRequest(pull) => ReviewKey::new(
                proofread_review::ReviewSourceId::new(pull.draft_source.clone()),
                proofread_review::ReviewId::new(pull.draft_review.clone()),
            ),
        }
    }

    pub(crate) fn key(&self) -> ReviewKey {
        Self::key_of(&self.review)
    }

    /// What the title bar calls the review: "topic into main", or "#12".
    pub(crate) fn short_name(&self) -> String {
        match self.review.subject() {
            SavedSubject::Branch(branch) => {
                format!("{} into {}", branch.feature.name(), branch.target.name())
            }
            SavedSubject::PullRequest(pull) => pull_number(&pull.address)
                .map_or_else(|| pull.title.clone(), |number| format!("#{number}")),
        }
    }

    /// What a list calls the review: the short name, and a pull request's title.
    pub(crate) fn name(&self) -> String {
        match self.review.subject() {
            SavedSubject::Branch(_) => self.short_name(),
            SavedSubject::PullRequest(pull) => match pull_number(&pull.address) {
                Some(number) if !pull.title.is_empty() => format!("#{number} {}", pull.title),
                Some(number) => format!("#{number}"),
                None => pull.title.clone(),
            },
        }
    }
}

/// The number a pull request's address ends in, when it ends in one.
fn pull_number(address: &str) -> Option<&str> {
    let last = address
        .split(['#', '?'])
        .next()?
        .trim_end_matches('/')
        .rsplit('/')
        .next()?;
    (!last.is_empty() && last.chars().all(|character| character.is_ascii_digit())).then_some(last)
}

/// Where this device keeps the records of the reviews it holds work for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewIndex {
    files: ReviewFiles,
    drafts: ReviewFiles,
    coverage: ReviewFiles,
}

impl ReviewIndex {
    /// The directory that belongs to the application state at `state`: a sibling
    /// of the drafts and the coverage, so a host that supplies no state keeps
    /// none of them.
    pub(crate) fn beside(state: &StateStore) -> Self {
        Self {
            files: review_files::beside(state, "reviews"),
            drafts: review_files::beside(state, DraftStore::DIRECTORY),
            coverage: review_files::beside(state, "coverage"),
        }
    }

    /// Replace the record of its review. An error means this change was not
    /// remembered; the previous record is intact.
    pub(crate) fn save(&self, known: &KnownReview) -> std::io::Result<()> {
        let document = Document {
            version: INDEX_VERSION,
            review: ReviewField::of(&known.review),
            worktree: known
                .worktree
                .as_ref()
                .and_then(|path| path.to_str().map(str::to_owned)),
            touched: known.touched,
            work: known.work,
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
    /// coverage file, from before records were kept.
    pub(crate) fn all(&self) -> Vec<KnownReview> {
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
        known.sort_by(|a, b| {
            b.touched
                .cmp(&a.touched)
                .then_with(|| a.short_name().cmp(&b.short_name()))
        });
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
                    proofread_review::ReviewSourceId::new(seen.source.clone()),
                    proofread_review::ReviewId::new(seen.review.clone()),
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
    const MAX_FOUND_BYTES: u64 = 8 * 1024 * 1024;
    let file = std::fs::File::open(path).ok()?;
    let touched = file
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|age| i64::try_from(age.as_secs()).ok())?;
    let mut text = String::new();
    file.take(MAX_FOUND_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_FOUND_BYTES {
        return None;
    }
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
                SavedSubject::Branch(crate::state::SavedBranch {
                    repository: repository.to_owned(),
                    target: crate::state::SavedRevision::new(target, base),
                    feature: crate::state::SavedRevision::new(feature, head),
                    mode: proofread_review::BranchComparisonMode::MergeBase,
                }),
                checkout.filter(|path| path.is_dir()),
                unopenable,
            )
        }
        None => (
            SavedSubject::PullRequest(crate::state::SavedPullRequest {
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
        review: SavedReview::new(subject, crate::state::SavedPlace::default())?,
        worktree,
        touched: found.touched,
        work: true,
        covered: None,
        unopenable,
    })
}

fn read(path: &std::path::Path) -> Option<KnownReview> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > MAX_BYTES {
        return None;
    }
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
        touched: document.touched,
        work: document.work,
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
    touched: i64,
    #[serde(default)]
    work: bool,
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
    use crate::state::{SavedBranch, SavedPlace, SavedPullRequest, SavedRevision};
    use proofread_review::BranchComparisonMode;
    use tempfile::TempDir;

    fn branch(feature: &str) -> SavedReview {
        SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                repository: "/work/project/.git".to_owned(),
                target: SavedRevision::new("main", "1111111111111111111111111111111111111111"),
                feature: SavedRevision::new(feature, "2222222222222222222222222222222222222222"),
                mode: BranchComparisonMode::MergeBase,
            }),
            SavedPlace::default(),
        )
        .expect("a review")
    }

    fn known(feature: &str, touched: i64) -> KnownReview {
        KnownReview {
            review: branch(feature),
            worktree: Some(PathBuf::from("/work/project")),
            touched,
            work: true,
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
        let index = ReviewIndex::beside(&StateStore::at(directory.path().join("workspace.json")));
        index.save(&known("older", 10)).expect("save");
        index.save(&known("newer", 20)).expect("save");
        let names: Vec<String> = index.all().iter().map(KnownReview::short_name).collect();
        assert_eq!(names, ["newer into main", "older into main"]);
        assert_eq!(index.all()[0], known("newer", 20));
    }

    #[test]
    fn saving_a_review_again_replaces_its_record() {
        let directory = TempDir::new().expect("a directory");
        let index = ReviewIndex::beside(&StateStore::at(directory.path().join("workspace.json")));
        index.save(&known("topic", 10)).expect("save");
        index.save(&known("topic", 30)).expect("save");
        assert_eq!(index.all(), vec![known("topic", 30)]);
    }

    #[test]
    fn an_unreadable_record_is_a_review_that_is_not_listed() {
        let directory = TempDir::new().expect("a directory");
        let index = ReviewIndex::beside(&StateStore::at(directory.path().join("workspace.json")));
        index.save(&known("topic", 10)).expect("save");
        let stray = directory.path().join("reviews/.stray.tmp");
        std::fs::write(&stray, b"{").expect("a torn temporary file");
        std::fs::write(directory.path().join("reviews/broken.json"), b"{ not json")
            .expect("a damaged record");
        assert_eq!(index.all(), vec![known("topic", 10)]);
    }

    #[test]
    fn a_pull_request_is_named_by_its_number_and_its_title() {
        let review = SavedReview::new(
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
        .expect("a review");
        let known = KnownReview {
            review,
            worktree: None,
            touched: 0,
            work: false,
            covered: None,
            unopenable: None,
        };
        assert_eq!(known.short_name(), "#12");
        assert_eq!(known.name(), "#12 Add the reader");
    }
}
