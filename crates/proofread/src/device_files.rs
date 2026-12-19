//! What Proofread keeps on this device: how much it is, and which copies of
//! uncommitted files a review still needs. All of it reads folders, so it is
//! for the background.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use proofread_git::{Copies, OldCopies, RepositoryOpen, is_uncommitted_name};
use proofread_review_index::{KnownReview, ReviewIndex};
use proofread_review_store::{CoverageStore, DraftStore, PublicationStore};
use proofread_workspace_store::{SavedReview, SavedSubject};

use crate::review_files::drafts;
use crate::state::StateStore;

/// More files than these are not counted.
const MAX_FILES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) bytes: u64,
    /// There was more than was counted.
    pub(crate) is_more: bool,
}

/// What the window knows that the files may not say yet.
#[derive(Clone)]
pub(crate) struct Place {
    pub(crate) store: Option<StateStore>,
    pub(crate) known: Vec<KnownReview>,
    pub(crate) open: Option<SavedReview>,
    pub(crate) repository: Option<PathBuf>,
}

/// The copies in each of the repositories that have some.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) copies: Vec<(PathBuf, Copies)>,
    /// The stores that cannot be read, and why.
    pub(crate) problems: Vec<String>,
}

impl Kept {
    pub(crate) fn size(&self) -> u64 {
        self.copies.iter().map(|(_, copies)| copies.size).sum()
    }

    pub(crate) fn count(&self) -> usize {
        self.copies.iter().map(|(_, copies)| copies.count).sum()
    }

    pub(crate) fn old(&self) -> Old {
        let has_old = self.copies.iter().filter(|(_, it)| !it.old.is_empty());
        Old(has_old
            .map(|(path, copies)| (path.clone(), copies.old.clone()))
            .collect())
    }
}

/// What a question to clear them is about, and all that a yes deletes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Old(Vec<(PathBuf, OldCopies)>);

impl Old {
    pub(crate) fn count(&self) -> usize {
        self.0.iter().map(|(_, old)| old.count()).sum()
    }

    pub(crate) fn size(&self) -> u64 {
        self.0.iter().map(|(_, old)| old.size()).sum()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cleared {
    pub(crate) copies: usize,
    pub(crate) size: u64,
    pub(crate) problems: Vec<String>,
}

impl Place {
    /// What reviews are kept in, if there is any.
    pub(crate) fn reviews_size(&self) -> Option<Size> {
        let folder = self.reviews_folder()?;
        let names = [
            DraftStore::DIRECTORY,
            CoverageStore::DIRECTORY,
            PublicationStore::DIRECTORY,
            ReviewIndex::DIRECTORY,
        ];
        size_of(names.map(|name| folder.join(name)).to_vec(), MAX_FILES)
    }

    pub(crate) fn reviews_folder(&self) -> Option<&Path> {
        self.store.as_ref()?.path().parent()
    }

    fn all_known(&self) -> Vec<KnownReview> {
        let saved = self.store.as_ref().map(crate::review_index::beside);
        let saved = saved.map(|index| index.all()).unwrap_or_default();
        self.known.iter().cloned().chain(saved).collect()
    }

    fn repositories(&self, known: &[KnownReview]) -> Vec<PathBuf> {
        let saved = self.store.as_ref().map(StateStore::load);
        let recent = saved.iter().flat_map(|saved| saved.recents());
        let recent = recent.filter(|entry| entry.host().is_none());
        let of_reviews = known.iter().filter(|known| known.host.is_none());
        let all = (self.repository.iter().map(PathBuf::as_path))
            .chain(recent.map(|entry| entry.worktree()))
            .chain(of_reviews.filter_map(|known| known.worktree.as_deref()));
        let mut paths: Vec<PathBuf> = Vec::new();
        for path in all {
            if path.is_absolute() && !paths.iter().any(|known| known == path) {
                paths.push(path.to_owned());
            }
        }
        paths
    }

    /// The ids of the copies to keep: those of the review that is open here, or
    /// was when another window or the last run wrote it down, and those of
    /// every review with words of the reviewer that can be opened again. That its
    /// checkout is not there does not count: the copies are with the repository,
    /// and it can be opened again at any other checkout or when a disk is back.
    fn needed(&self, known: &[KnownReview]) -> HashSet<String> {
        let saved = self.store.as_ref().map(StateStore::load);
        let saved = saved.as_ref().and_then(|saved| saved.review());
        let mut needed: HashSet<String> = { self.open.iter() }
            .chain(saved)
            .flat_map(copies_of)
            .collect();
        let drafts = self.store.as_ref().map(drafts);
        for known in known {
            let copies = copies_of(&known.review);
            if copies.is_empty() || known.unopenable.is_some() {
                continue;
            }
            let may_hold_words = |drafts: &DraftStore| drafts.may_hold_words(&known.key());
            if known.unsent > 0 || drafts.as_ref().is_some_and(may_hold_words) {
                needed.extend(copies);
            }
        }
        needed
    }

    pub(crate) fn look(&self) -> Kept {
        let known = self.all_known();
        let needed = self.needed(&known);
        let mut kept = Kept::default();
        // A repository is found at each of its worktrees.
        let mut found = BTreeSet::new();
        for path in self.repositories(&known) {
            let (RepositoryOpen::Ready(summary) | RepositoryOpen::Unborn(summary)) =
                proofread_git::open(&path)
            else {
                continue;
            };
            if !found.insert(summary.id().as_str().to_owned()) {
                continue;
            }
            match proofread_git::read_copies(&path, &needed) {
                Ok(Some(copies)) => kept.copies.push((path, copies)),
                Ok(None) => {}
                Err(problem) => kept.problems.push(problem.message().to_owned()),
            }
        }
        kept
    }

    /// Deletes no more than `asked`, and of that only what is old now too.
    pub(crate) fn clear(&self, asked: &Old) -> Cleared {
        let mut cleared = Cleared::default();
        for (path, old) in &asked.0 {
            // Just before, as a finding can have been written meanwhile.
            let needed = self.needed(&self.all_known());
            match proofread_git::clear_copies(path, old, &needed) {
                Ok(ended) => {
                    cleared.copies += ended.copies;
                    cleared.size += ended.size;
                    if let Some(why) = ended.why {
                        let files = match ended.failed {
                            1 => "1 file".to_owned(),
                            count => format!("{count} files"),
                        };
                        let of = path.display();
                        let problem = format!("{files} in {of} could not be deleted: {why}.");
                        cleared.problems.push(problem);
                    }
                }
                Err(problem) => cleared.problems.push(problem.message().to_owned()),
            }
        }
        cleared
    }
}

/// The ids of the copies that a review is read from, or says what is new since.
pub(crate) fn copies_of(review: &SavedReview) -> Vec<String> {
    let SavedSubject::Branch(branch) = review.subject() else {
        return Vec::new();
    };
    if !is_uncommitted_name(branch.feature.name()) {
        return Vec::new();
    }
    let since = review.since().map(|since| since.from.clone());
    let update = review.update().map(|update| update.from.1.clone());
    [Some(branch.feature.id().to_owned()), since, update]
        .into_iter()
        .flatten()
        .collect()
}

/// Of no more than `most` files under the folders, none of them reached by a
/// link.
fn size_of(mut folders: Vec<PathBuf>, most: usize) -> Option<Size> {
    let mut size = None;
    let mut left = most;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if left == 0 {
                return size.map(|bytes| Size {
                    bytes,
                    is_more: true,
                });
            }
            left -= 1;
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if found.is_dir() {
                folders.push(entry.path());
            } else {
                *size.get_or_insert(0) += found.len();
            }
        }
    }
    size.map(|bytes| Size {
        bytes,
        is_more: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::BranchComparisonMode;
    use proofread_workspace_store::{
        SavedBranch, SavedPlace, SavedRevision, SavedSince, SavedWorkspace,
    };

    const NAME: &str = "uncommitted changes";

    fn review(repository: &str, name: &str, id: &str) -> SavedReview {
        let branch = SavedBranch {
            repository: repository.to_owned(),
            target: SavedRevision::new("HEAD", "base"),
            feature: SavedRevision::new(name, id),
            mode: BranchComparisonMode::TipToTip,
            on: None,
            shape: None,
            facts: None,
        };
        SavedReview::new(SavedSubject::Branch(branch), SavedPlace::default()).expect("it fits")
    }

    fn known(review: SavedReview, worktree: &Path) -> KnownReview {
        KnownReview {
            review,
            worktree: Some(worktree.to_owned()),
            host: None,
            touched: 0,
            work: true,
            unsent: 1,
            sent: false,
            covered: None,
            unopenable: None,
        }
    }

    #[test]
    fn a_size_says_when_there_was_more() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let folder = root.path().join("drafts");
        std::fs::create_dir(&folder).expect("a folder");
        let size = |most| size_of(vec![root.path().to_owned()], most);
        assert_eq!(size(10), None);
        for name in ["a", "b"] {
            std::fs::write(folder.join(name), "1234").expect("a file");
        }
        let counted = |bytes, is_more| Some(Size { bytes, is_more });
        assert_eq!(size(3), counted(8, false), "the folder and its two files");
        assert_eq!(size(2), counted(4, true));
    }

    #[test]
    fn a_review_needs_its_copies_when_it_is_open_or_has_words_and_can_be_opened() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let there = root.path();
        let store = StateStore::at(there.join("workspace.json"));
        let since = SavedSince {
            from: "since".to_owned(),
            commits: 1,
            rewritten: false,
            shown: true,
        };
        let open = review("/open/.git", NAME, "open").with_since(Some(since));
        let elsewhere = review("/elsewhere/.git", NAME, "elsewhere");
        let saved = SavedWorkspace::default().with_review(Some(elsewhere));
        store.save(&saved).expect("what another window had open");

        let written = known(review("/written/.git", NAME, "written"), there);
        let marked = KnownReview {
            unsent: 0,
            ..known(review("/marked/.git", NAME, "marked"), there)
        };
        let away = known(review("/away/.git", NAME, "away"), &there.join("away"));
        let refused = KnownReview {
            unopenable: Some("its checkout is gone".to_owned()),
            ..known(review("/refused/.git", NAME, "refused"), there)
        };
        let branch = known(review("/branch/.git", "topic", "a commit"), there);
        let place = Place {
            store: Some(store.clone()),
            known: Vec::new(),
            open: Some(open),
            repository: None,
        };
        let all = [written, marked.clone(), away, refused, branch];
        let needed = |all: &[KnownReview]| {
            let mut needed: Vec<String> = place.needed(all).into_iter().collect();
            needed.sort();
            needed
        };
        assert_eq!(
            needed(&all),
            ["away", "elsewhere", "open", "since", "written"]
        );

        // A draft that cannot be read may hold anything.
        let drafts = crate::review_files::beside(&store, DraftStore::DIRECTORY);
        let draft = drafts.path(&marked.key(), "json");
        std::fs::create_dir(draft.parent().expect("a folder")).expect("the drafts");
        std::fs::write(draft, "{").expect("a draft");
        assert!(needed(&all).contains(&"marked".to_owned()));
    }
}
