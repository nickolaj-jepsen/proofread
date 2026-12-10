//! The reviews this device holds work for: composition's half.
//!
//! The records, and the reviews older drafts and marks name, are kept and read
//! by [`proofread_review_index::ReviewIndex`]. Composition places its directory
//! beside the drafts and the coverage, and owns what the window calls each
//! review.

use proofread_review_index::{KnownReview, ReviewIndex};
use proofread_review_store::{CoverageStore, DraftStore};

use crate::review_files;
use crate::review_name::ReviewKind;
use crate::state::StateStore;
use proofread_workspace_store::{SavedBranch, SavedSubject};

/// The records that belong to the application state at `state`: a sibling of
/// the drafts and the coverage, so a host that supplies no state keeps none of
/// them.
pub(crate) fn beside(state: &StateStore) -> ReviewIndex {
    ReviewIndex::new(
        review_files::beside(state, ReviewIndex::DIRECTORY),
        review_files::beside(state, DraftStore::DIRECTORY),
        review_files::beside(state, CoverageStore::DIRECTORY),
    )
}

/// Put `reviews` in the order the lists show them: most recently touched
/// first, and by what the title bar calls them when touched at once.
pub(crate) fn order(reviews: &mut [KnownReview]) {
    reviews.sort_by(|a, b| {
        b.touched
            .cmp(&a.touched)
            .then_with(|| short_name(a).cmp(&short_name(b)))
    });
}

/// What the title bar calls the review: "topic into main", or "#12".
pub(crate) fn short_name(known: &KnownReview) -> String {
    match known.review.subject() {
        SavedSubject::Branch(branch) => {
            crate::review_name::title(&kind_of(branch), &branch.facts.clone().unwrap_or_default())
        }
        SavedSubject::PullRequest(pull) => pull_number(&pull.address)
            .map_or_else(|| pull.title.clone(), |number| format!("#{number}")),
    }
}

/// What the saved review is of, as its name goes.
fn kind_of(branch: &SavedBranch) -> ReviewKind<'_> {
    ReviewKind::of(
        branch.target.name(),
        branch.feature.name(),
        branch.on.as_deref(),
        branch.shape.as_ref(),
    )
}

/// The line that says more than a branch review's name, from what its commits
/// were when they were read: the picker's hint. Nothing when the record holds
/// no facts, or a review of two named branches.
pub(crate) fn detail(known: &KnownReview, now: i64) -> Option<String> {
    let SavedSubject::Branch(branch) = known.review.subject() else {
        return None;
    };
    crate::review_name::detail(&kind_of(branch), branch.facts.as_ref()?, now)
}

/// What a list calls the review: the short name, and a pull request's title.
pub(crate) fn name(known: &KnownReview) -> String {
    match known.review.subject() {
        SavedSubject::Branch(_) => short_name(known),
        SavedSubject::PullRequest(pull) => match pull_number(&pull.address) {
            Some(number) if !pull.title.is_empty() => format!("#{number} {}", pull.title),
            Some(number) => format!("#{number}"),
            None => pull.title.clone(),
        },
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

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::BranchComparisonMode;
    use proofread_workspace_store::{
        SavedBranch, SavedPlace, SavedPullRequest, SavedReview, SavedRevision,
    };
    use tempfile::TempDir;

    /// The whole path through composition, as an earlier build laid it out:
    /// `reviews/<digest>.json` beside the workspace file.
    #[test]
    fn a_review_is_saved_at_the_literal_path_earlier_builds_used() {
        let directory = TempDir::new().expect("a directory");
        let review = SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                repository: "/work/project/.git".to_owned(),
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
        beside(&StateStore::at(directory.path().join("workspace.json")))
            .save(&KnownReview {
                review,
                worktree: None,
                host: None,
                touched: 10,
                work: true,
                unsent: 0,
                sent: false,
                covered: None,
                unopenable: None,
            })
            .expect("save");
        let names = std::fs::read_dir(directory.path().join("reviews"))
            .expect("the records' directory")
            .map(|entry| entry.expect("an entry").path())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                directory
                    .path()
                    .join("reviews/c21a3f4c44386294a4af1935a37cb6cf.json")
            ]
        );
    }

    fn touch(path: &std::path::Path, seconds: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| {
                file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            })
            .expect("the file's time");
    }

    /// The drafts' directory and the coverage's are two parameters of the
    /// index: a swap would list nothing, or the wrong review, from these.
    #[test]
    fn a_draft_beside_the_state_is_listed_as_its_review() {
        let directory = TempDir::new().expect("a directory");
        let drafts = directory.path().join("drafts");
        std::fs::create_dir_all(&drafts).expect("the drafts' directory");
        let (name, bytes) = (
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
        std::fs::write(drafts.join(name), bytes).expect("an earlier draft");
        touch(&drafts.join(name), 1_765_000_000);

        let listed = beside(&StateStore::at(directory.path().join("workspace.json"))).all();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(short_name(&listed[0]), "topic into main");
        assert_eq!(listed[0].touched, 1_765_000_000);
        assert!(listed[0].work);
    }

    /// A review only a coverage file knows is listed by the address its mark
    /// names, as a pull request: the file does not say which kind it was.
    #[test]
    fn a_coverage_file_beside_the_state_is_listed_as_its_review() {
        let directory = TempDir::new().expect("a directory");
        let coverage = directory.path().join("coverage");
        std::fs::create_dir_all(&coverage).expect("the coverage's directory");
        let path = coverage.join("989beb5857cfc30ecc2f4bef0619dec3.json");
        std::fs::write(
            &path,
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
        .expect("an earlier coverage file");
        touch(&path, 1_765_000_000);
        assert!(!directory.path().join("reviews").exists(), "no record");

        let listed = beside(&StateStore::at(directory.path().join("workspace.json"))).all();
        assert_eq!(listed.len(), 1, "{listed:?}");
        match listed[0].review.subject() {
            SavedSubject::PullRequest(pull) => {
                assert_eq!(pull.draft_source, "git/repo");
                assert_eq!(pull.draft_review, "main..two");
            }
            other => panic!("not a pull request: {other:?}"),
        }
        assert_eq!(listed[0].touched, 1_765_000_000);
        assert!(listed[0].work);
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
            host: None,
            touched: 0,
            work: false,
            unsent: 0,
            sent: false,
            covered: None,
            unopenable: None,
        };
        assert_eq!(short_name(&known), "#12");
        assert_eq!(name(&known), "#12 Add the reader");
    }
}
