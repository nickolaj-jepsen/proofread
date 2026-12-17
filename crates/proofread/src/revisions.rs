//! A review that has fallen behind its source, and the update that catches it up.
//!
//! The review on screen is pinned: a branch or a pull request that moves
//! afterwards does not change what the reviewer reads. This module holds what
//! the workspace knows about that gap — which revision moved, how, and what the
//! reviewer has said about it — and the words it is announced in. It makes no
//! request and touches no repository; checking and updating are the workspace's
//! commands, and this is only their record.

use proofread_comparison::short_revision;
use std::collections::BTreeSet;

use proofread_coverage::ChangeIdentity;
use proofread_review::{Comparison, FileId};

/// One side of a review that moved, by the names a reviewer reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    /// What the side is called: `feature branch`, `target branch`, `head`,
    /// `base`.
    pub(crate) role: &'static str,
    /// The name it was pinned by (a branch name; empty when the forge gave none).
    pub(crate) name: String,
    /// The full id it is pinned to.
    pub(crate) from: String,
    /// The full id it is now, or nothing when it is gone.
    pub(crate) to: Option<String>,
    pub(crate) kind: MoveKind,
}

/// What the two sides of a review of uncommitted changes are called.
pub(crate) const UNCOMMITTED_ROLES: (&str, &str) = ("HEAD", "files");

/// How a side moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoveKind {
    /// The pinned commit is behind the new tip by this many commits.
    Commits(usize),
    /// The pinned commit is not behind the new tip: history was rewritten.
    Rewritten,
    /// Only the forge's word that it moved: it says nothing about how.
    Newer,
    /// The branch no longer exists.
    Deleted,
}

/// Where a gap was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Branches of a local repository.
    Local,
    /// The files of a checkout, under a review of what was not committed.
    Uncommitted,
    /// A pull request on a forge, named by the provider's title.
    Forge,
}

/// What a check found newer than what the review is pinned to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Behind {
    pub(crate) origin: Origin,
    /// The side or sides that moved, the feature or head first.
    pub(crate) moves: Vec<Move>,
}

impl Behind {
    /// Whether there is anything to update to: a deleted branch has no newer
    /// revision, so the review can only stay where it is.
    pub(crate) fn is_updatable(&self) -> bool {
        !self.moves.iter().any(|m| m.kind == MoveKind::Deleted)
    }

    /// The sentence the notice says. A forge's notice names the provider by
    /// `provider_title`; a local branch names none.
    pub(crate) fn text(&self, provider_title: &str) -> String {
        match self.origin {
            Origin::Uncommitted if self.is_updatable() => {
                "The files have changed since this review read them".to_owned()
            }
            Origin::Uncommitted => {
                "Nothing is uncommitted here any more: this review stays as it was".to_owned()
            }
            Origin::Local => self
                .moves
                .iter()
                .map(local_sentence)
                .collect::<Vec<_>>()
                .join(" · "),
            Origin::Forge => forge_sentence(provider_title, &self.moves),
        }
    }

    /// The same facts with every id in full, for the tooltip and the accessible
    /// name.
    pub(crate) fn full(&self) -> String {
        if self.origin == Origin::Uncommitted {
            return self.text("");
        }
        self.moves
            .iter()
            .map(|m| match &m.to {
                Some(to) => format!("{} {}: {} → {}", m.role, m.name, m.from, to),
                None => format!("{} {}: {} → gone", m.role, m.name, m.from),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn plural(count: usize) -> String {
    match count {
        1 => "1 new commit".to_owned(),
        count => format!("{count} new commits"),
    }
}

fn local_sentence(m: &Move) -> String {
    let capital = {
        let mut chars = m.role.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
            .unwrap_or_default()
    };
    let arrow =
        m.to.as_deref()
            .map(|to| format!("{} → {}", short_revision(&m.from), short_revision(to)));
    match (&m.kind, arrow) {
        (MoveKind::Deleted, _) => format!(
            "The {} {} was deleted: this review stays at {} and has nothing to update to.",
            m.role,
            m.name,
            short_revision(&m.from)
        ),
        (MoveKind::Commits(count), Some(arrow)) => {
            format!("The {} moved: {arrow} ({})", m.role, plural(*count))
        }
        (MoveKind::Rewritten, Some(arrow)) => {
            format!("The {} was rewritten: {arrow}", m.role)
        }
        (_, Some(arrow)) => format!("{capital} moved: {arrow}"),
        (_, None) => format!("{capital} moved"),
    }
}

fn forge_sentence(provider_title: &str, moves: &[Move]) -> String {
    let arrow = |m: &Move| match &m.to {
        Some(to) => format!("{} → {}", short_revision(&m.from), short_revision(to)),
        None => short_revision(&m.from),
    };
    match moves {
        [only] => format!(
            "{provider_title} has a newer {}: {}",
            only.role,
            arrow(only)
        ),
        many => {
            let roles = many
                .iter()
                .map(|m| m.role)
                .collect::<Vec<_>>()
                .join(" and ");
            let each = many
                .iter()
                .map(|m| format!("{} {}", m.role, arrow(m)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{provider_title} has a newer {roles}: {each}")
        }
    }
}

/// Where a check or an update stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Progress {
    #[default]
    Idle,
    Working,
    /// It failed, in the words shown to the reviewer.
    Failed(String),
}

/// What an update did, kept so the reviewer can see where to look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Applied {
    /// What the two sides are called: `target`/`feature`, or `base`/`head`.
    pub(crate) roles: (&'static str, &'static str),
    /// The pinned base and head before.
    pub(crate) from: (String, String),
    /// The pinned base and head now.
    pub(crate) to: (String, String),
    /// The paths whose change differs from before, or is new.
    pub(crate) changed: BTreeSet<String>,
    /// How many files of the earlier review are no longer in it.
    pub(crate) left: usize,
    /// How many of those the reviewer (or the automatic rule) had covered. Their
    /// marks are kept but count in no total.
    pub(crate) covered_left: usize,
    /// What the update did to where the reviewer was reading.
    pub(crate) notes: Vec<String>,
}

impl Applied {
    /// What the update means for the reviewer's coverage, in words, when
    /// coverage is shown: how many files they had covered need another look
    /// (`attention`, as the marks stand now) and how many are gone.
    pub(crate) fn coverage_phrases(&self, attention: usize) -> Vec<String> {
        let mut phrases = Vec::new();
        match attention {
            0 => {}
            1 => phrases.push("1 file you had reviewed changed and needs another look".to_owned()),
            count => phrases.push(format!(
                "{count} files you had reviewed changed and need another look"
            )),
        }
        match self.covered_left {
            0 => {}
            1 => phrases.push("1 file you had reviewed is no longer in the review".to_owned()),
            count => phrases.push(format!(
                "{count} files you had reviewed are no longer in the review"
            )),
        }
        phrases
    }

    /// The line the header carries after an update: what the review moved from
    /// and to, and how many files differ from before.
    pub(crate) fn summary(&self) -> String {
        let count = match self.changed.len() {
            0 => "no file's changes differ from before".to_owned(),
            1 => "1 file changed since your last read".to_owned(),
            count => format!("{count} files changed since your last read"),
        };
        let mut sides = Vec::new();
        for (role, from, to) in [
            (self.roles.0, &self.from.0, &self.to.0),
            (self.roles.1, &self.from.1, &self.to.1),
        ] {
            // The id of kept files is no one's to look up.
            if from != to && role != UNCOMMITTED_ROLES.1 {
                sides.push(format!(
                    "{role} {} → {}",
                    short_revision(from),
                    short_revision(to)
                ));
            }
        }
        let mut text = if sides.is_empty() {
            format!("Updated · {count}")
        } else {
            format!("Updated · {} · {count}", sides.join(", "))
        };
        if self.left > 0 {
            text.push_str(&format!(
                " · {} left the review",
                match self.left {
                    1 => "1 file".to_owned(),
                    left => format!("{left} files"),
                }
            ));
        }
        text
    }

    /// The same facts with every id in full.
    pub(crate) fn full(&self) -> String {
        format!(
            "{} {} → {}\n{} {} → {}",
            self.roles.0, self.from.0, self.to.0, self.roles.1, self.from.1, self.to.1
        )
    }
}

/// What an update does to where the reviewer is, and which files to look at.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UpdatePlan {
    /// The file, its path and the change to land on, when the reviewer's file is
    /// still in the review. `None` means the first file.
    pub(crate) landing: Option<(FileId, String, usize)>,
    /// What the update did to the reading position, in words, when it did
    /// anything.
    pub(crate) notes: Vec<String>,
    /// The paths whose change differs from before, or is new.
    pub(crate) changed: BTreeSet<String>,
    /// How many files of the earlier review are no longer in it.
    pub(crate) left: usize,
}

/// Decide where the reviewer lands in `new`, and which files differ from `old`.
///
/// `place` is the file (identity and path) and the change the reviewer was on.
/// A file is the same file when its identity or its path is still in the
/// comparison; its change is the same when before/after paths, contents and
/// modes all match. A reviewer is never moved silently: every move says why.
pub(crate) fn plan_update(
    old: Option<&Comparison>,
    place: Option<(&FileId, &str, usize)>,
    new: &Comparison,
) -> UpdatePlan {
    let counterpart = |id: &FileId, path: &str| {
        new.file(id)
            .or_else(|| new.files().iter().find(|file| file.path() == path))
    };
    let mut changed = BTreeSet::new();
    let mut left = 0;
    if let Some(old) = old {
        for file in new.files() {
            let before = old.file(file.id()).or_else(|| {
                old.files()
                    .iter()
                    .find(|earlier| earlier.path() == file.path())
            });
            let same =
                before.is_some_and(|before| ChangeIdentity::of(before) == ChangeIdentity::of(file));
            if !same {
                changed.insert(file.path().to_owned());
            }
        }
        left = old
            .files()
            .iter()
            .filter(|earlier| counterpart(earlier.id(), earlier.path()).is_none())
            .count();
    }
    let mut notes = Vec::new();
    let mut landing = None;
    if let (Some(old), Some((id, path, change))) = (old, place) {
        match counterpart(id, path) {
            Some(file) => {
                let identical = old
                    .file(id)
                    .or_else(|| old.files().iter().find(|earlier| earlier.path() == path))
                    .is_some_and(|before| ChangeIdentity::of(before) == ChangeIdentity::of(file));
                if identical {
                    landing = Some((file.id().clone(), file.path().to_owned(), change));
                } else {
                    landing = Some((file.id().clone(), file.path().to_owned(), 0));
                    notes.push(format!(
                        "{} changed in this update, so you are at the top of the file.",
                        file.path()
                    ));
                }
            }
            None => notes.push(format!(
                "{path} is no longer in this review, so you are on the first file."
            )),
        }
    }
    UpdatePlan {
        landing,
        notes,
        changed,
        left,
    }
}

/// Everything the workspace knows about a review being behind.
#[derive(Default)]
pub(crate) struct Revisions {
    behind: Option<Behind>,
    pub(crate) check: Progress,
    pub(crate) update: Progress,
    /// A plain refusal of the last update command, such as unsaved words.
    pub(crate) refused: Option<String>,
    pub(crate) applied: Option<Applied>,
    /// Whether the check under way was asked for, so it answers even when it
    /// finds nothing.
    pub(crate) explicit: bool,
    /// What the last asked-for check found when there was nothing to update to.
    pub(crate) checked: Option<String>,
}

impl Revisions {
    /// The gap found. It is announced for as long as it stands: it is closed by
    /// updating the review, or by the branch or pull request moving back.
    pub(crate) fn behind(&self) -> Option<&Behind> {
        self.behind.as_ref()
    }

    /// Record what a check found: a gap, or none.
    pub(crate) fn found(&mut self, behind: Option<Behind>) {
        self.behind = behind;
        self.check = Progress::Idle;
    }

    /// Forget everything about the review that was on screen.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// An update has been applied: the gap is closed.
    pub(crate) fn updated(&mut self, applied: Applied) {
        self.behind = None;
        self.update = Progress::Idle;
        self.check = Progress::Idle;
        self.refused = None;
        self.applied = Some(applied);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{ChangedFile, ComparisonId, Content, FileSide, Snapshot, SnapshotId};

    fn comparison(files: Vec<(&str, &str)>) -> Comparison {
        Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("o"), "base"),
            Snapshot::new(SnapshotId::new("m"), "head"),
            files.into_iter().map(|(path, text)| {
                ChangedFile::new(
                    FileId::new(path),
                    FileSide::present(path, Content::text("old\n")),
                    FileSide::present(path, Content::text(text)),
                )
            }),
        )
    }

    #[test]
    fn an_identical_change_keeps_the_place_and_a_changed_one_goes_to_the_top() {
        let old = comparison(vec![("a.rs", "a\n"), ("b.rs", "b\n")]);
        let new = comparison(vec![("a.rs", "a\n"), ("b.rs", "B\n"), ("c.rs", "c\n")]);
        let plan = plan_update(Some(&old), Some((&FileId::new("a.rs"), "a.rs", 2)), &new);
        assert_eq!(
            plan.landing,
            Some((FileId::new("a.rs"), "a.rs".to_owned(), 2))
        );
        assert!(plan.notes.is_empty());
        assert_eq!(
            plan.changed,
            BTreeSet::from(["b.rs".to_owned(), "c.rs".to_owned()])
        );

        let plan = plan_update(Some(&old), Some((&FileId::new("b.rs"), "b.rs", 1)), &new);
        assert_eq!(
            plan.landing,
            Some((FileId::new("b.rs"), "b.rs".to_owned(), 0))
        );
        assert_eq!(
            plan.notes,
            vec!["b.rs changed in this update, so you are at the top of the file.".to_owned()]
        );
    }

    #[test]
    fn a_file_that_left_the_review_says_so_and_lands_on_the_first_file() {
        let old = comparison(vec![("a.rs", "a\n"), ("b.rs", "b\n")]);
        let new = comparison(vec![("a.rs", "a\n")]);
        let plan = plan_update(Some(&old), Some((&FileId::new("b.rs"), "b.rs", 0)), &new);
        assert_eq!(plan.landing, None);
        assert_eq!(plan.left, 1);
        assert_eq!(
            plan.notes,
            vec!["b.rs is no longer in this review, so you are on the first file.".to_owned()]
        );
    }

    fn applied(covered_left: usize) -> Applied {
        Applied {
            roles: ("target", "feature"),
            from: ("a".to_owned(), "b".to_owned()),
            to: ("c".to_owned(), "d".to_owned()),
            changed: BTreeSet::new(),
            left: 0,
            covered_left,
            notes: Vec::new(),
        }
    }

    #[test]
    fn the_coverage_words_of_an_update_count_files_in_plain_language() {
        assert!(applied(0).coverage_phrases(0).is_empty());
        assert_eq!(
            applied(0).coverage_phrases(1),
            ["1 file you had reviewed changed and needs another look"]
        );
        assert_eq!(
            applied(2).coverage_phrases(3),
            [
                "3 files you had reviewed changed and need another look",
                "2 files you had reviewed are no longer in the review"
            ]
        );
        assert_eq!(
            applied(1).coverage_phrases(0),
            ["1 file you had reviewed is no longer in the review"]
        );
    }

    fn moved(role: &'static str, kind: MoveKind) -> Move {
        Move {
            role,
            name: "topic".to_owned(),
            from: "abc1234000000000000000000000000000000000".to_owned(),
            to: Some("def5678000000000000000000000000000000000".to_owned()),
            kind,
        }
    }

    #[test]
    fn a_branch_that_gained_commits_says_how_many() {
        let behind = Behind {
            origin: Origin::Local,
            moves: vec![moved("feature branch", MoveKind::Commits(2))],
        };
        assert_eq!(
            behind.text("GitHub"),
            "The feature branch moved: abc1234 → def5678 (2 new commits)"
        );
        let one = Behind {
            origin: Origin::Local,
            moves: vec![moved("target branch", MoveKind::Commits(1))],
        };
        assert_eq!(
            one.text("GitHub"),
            "The target branch moved: abc1234 → def5678 (1 new commit)"
        );
    }

    #[test]
    fn rewritten_history_is_not_called_new_commits() {
        let behind = Behind {
            origin: Origin::Local,
            moves: vec![moved("feature branch", MoveKind::Rewritten)],
        };
        let text = behind.text("GitHub");
        assert_eq!(text, "The feature branch was rewritten: abc1234 → def5678");
        assert!(!text.contains("new commit"));
        assert!(behind.is_updatable());
    }

    #[test]
    fn a_deleted_branch_offers_no_update() {
        let mut gone = moved("feature branch", MoveKind::Deleted);
        gone.to = None;
        let behind = Behind {
            origin: Origin::Local,
            moves: vec![gone],
        };
        assert!(!behind.is_updatable());
        assert!(behind.text("GitHub").contains("was deleted"));
        assert!(behind.text("GitHub").contains("nothing to update to"));
    }

    #[test]
    fn a_pull_request_says_which_of_head_and_base_the_forge_moved() {
        let head = Behind {
            origin: Origin::Forge,
            moves: vec![moved("head", MoveKind::Newer)],
        };
        assert_eq!(
            head.text("GitHub"),
            "GitHub has a newer head: abc1234 → def5678"
        );
        assert_eq!(
            head.text("Example Forge"),
            "Example Forge has a newer head: abc1234 → def5678"
        );
        let both = Behind {
            origin: Origin::Forge,
            moves: vec![
                moved("base", MoveKind::Newer),
                moved("head", MoveKind::Newer),
            ],
        };
        assert_eq!(
            both.text("GitHub"),
            "GitHub has a newer base and head: base abc1234 → def5678, head abc1234 → def5678"
        );
    }

    #[test]
    fn a_gap_is_announced_for_as_long_as_it_stands() {
        let mut revisions = Revisions::default();
        let first = Behind {
            origin: Origin::Local,
            moves: vec![moved("feature branch", MoveKind::Commits(1))],
        };
        revisions.found(Some(first.clone()));
        assert_eq!(revisions.behind(), Some(&first));
        // The same gap found again, and a further move, are both announced.
        revisions.found(Some(first));
        assert!(revisions.behind().is_some());
        revisions.found(Some(Behind {
            origin: Origin::Local,
            moves: vec![moved("feature branch", MoveKind::Commits(2))],
        }));
        assert!(revisions.behind().is_some());
        // The branch moving back closes it.
        revisions.found(None);
        assert!(revisions.behind().is_none());
    }
}
