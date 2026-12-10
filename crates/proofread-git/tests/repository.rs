//! The adapter against temporary real repositories.
//!
//! Expected values are literals written from the fixture's own content, not
//! recomputed the way the adapter reads them.

mod support;

use proofread_comparison::{ComparisonId, Content, FileStatus, SnapshotId};
use proofread_git::{
    ComparisonBase, ComparisonParent, HeadState, Nearby, RepositoryOpen, describe_commit, nearby,
    open, read_commit, read_commit_based, read_history,
};
use support::{AUTHOR, AUTHORED_AT, Change, Fixture};

/// A fixture repository with three linear commits on `main`.
fn linear() -> Fixture {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace\n\nAdd the first window and its manifest.",
        &[
            Change::Text("Cargo.toml", "[workspace]\n"),
            Change::Text("notes.txt", "alpha\nbeta\n"),
        ],
    );
    fixture.commit(
        "Split the workspace",
        &[Change::Text("src/view.rs", "pub fn render() {}\n")],
    );
    fixture.commit(
        "Explain the sample",
        &[Change::Text("README.md", "# Proofread\n")],
    );
    fixture
}

#[test]
fn opening_a_repository_names_its_worktree_and_checked_out_branch() {
    let fixture = linear();
    let opened = open(fixture.path());
    let RepositoryOpen::Ready(summary) = opened else {
        panic!("a repository with commits opens as ready: {opened:?}");
    };
    assert_eq!(summary.path(), fixture.path());
    assert_eq!(
        summary.display_name(),
        fixture
            .path()
            .file_name()
            .expect("a directory name")
            .to_string_lossy()
    );
    assert_eq!(summary.workdir(), Some(fixture.path()));
    assert_eq!(
        summary.head(),
        &HeadState::Branch {
            name: "main".to_owned()
        }
    );
    assert!(
        summary.id().as_str().ends_with(".git"),
        "the identity is the repository's own Git directory: {}",
        summary.id()
    );
}

#[test]
fn an_unborn_repository_opens_and_says_it_has_no_commits_yet() {
    let fixture = Fixture::empty();
    match open(fixture.path()) {
        RepositoryOpen::Unborn(summary) => {
            assert_eq!(
                summary.head(),
                &HeadState::Unborn {
                    branch: Some("main".to_owned())
                }
            );
            assert!(
                read_history(fixture.path(), None, 10)
                    .expect("an unborn repository has an empty history")
                    .entries()
                    .is_empty()
            );
        }
        other => panic!("an unborn repository is reported as unborn: {other:?}"),
    }
}

/// An unborn `HEAD` is a fact about `HEAD`, not about configuration.
///
/// The repository here has commits on another branch, so Git's own
/// "empty repository" answer is false; `HEAD` still points at a branch that does
/// not exist, which is exactly an unborn checkout. The checkout being unborn
/// says nothing about the object store: `main` still names three commits.
#[test]
fn an_unborn_head_is_unborn_even_when_the_repository_holds_other_refs() {
    let fixture = linear();
    // A cached remote-tracking ref too, so this covers both kinds of tip.
    let head = fixture
        .repository()
        .head()
        .expect("a head")
        .target()
        .expect("a head target");
    fixture
        .repository()
        .reference("refs/remotes/origin/main", head, true, "cached remote ref")
        .expect("create the cached remote ref");
    std::fs::write(
        fixture.repository().path().join("HEAD"),
        "ref: refs/heads/never-created\n",
    )
    .expect("point the fixture HEAD at a branch that does not exist");

    match open(fixture.path()) {
        RepositoryOpen::Unborn(summary) => assert_eq!(
            summary.head(),
            &HeadState::Unborn {
                branch: Some("never-created".to_owned())
            }
        ),
        other => panic!("an unborn HEAD is reported as unborn: {other:?}"),
    }
    let refs_before = fixture.refs();
    let head_before = std::fs::read(fixture.repository().path().join("HEAD")).expect("HEAD bytes");
    let page = read_history(fixture.path(), None, 10)
        .expect("an orphaned checkout still has the history its other refs reach");
    // The checkout is unborn, but the repository is not empty: `main` and the
    // cached remote-tracking ref name commits, and the graph must show them.
    assert_eq!(
        page.entries().len(),
        3,
        "every commit the repository's refs reach is readable"
    );
    assert_eq!(page.entries()[0].subject(), "Explain the sample");
    assert!(
        page.ref_tips()
            .iter()
            .any(|tip| tip.name() == "refs/heads/main"),
        "a branch the checkout does not have checked out is still a tip"
    );
    assert!(
        page.ref_tips()
            .iter()
            .any(|tip| tip.name() == "refs/remotes/origin/main"),
        "a cached remote-tracking ref is a tip as well"
    );
    assert_eq!(fixture.refs(), refs_before, "reading created no ref");
    assert_eq!(
        std::fs::read(fixture.repository().path().join("HEAD")).expect("HEAD bytes"),
        head_before,
        "`HEAD` is unchanged"
    );
}

#[test]
fn a_directory_that_is_not_a_repository_is_refused_with_a_reason() {
    let directory = tempfile::TempDir::new().expect("a temporary directory");
    match open(directory.path()) {
        RepositoryOpen::Unusable { path, problem } => {
            assert_eq!(path, directory.path());
            assert!(
                problem.contains("does not look like a Git repository"),
                "the reason says what the directory is not: {problem}"
            );
            assert!(
                problem.contains(&directory.path().display().to_string()),
                "the reason names the directory the user chose: {problem}"
            );
        }
        other => panic!("a plain directory is not opened as a repository: {other:?}"),
    }
}

#[test]
fn history_is_read_newest_first_and_one_page_at_a_time() {
    let fixture = linear();
    let first = read_history(fixture.path(), None, 2).expect("the first page");
    assert_eq!(first.entries().len(), 2);
    assert!(first.has_more(), "a third commit remains on disk");
    assert_eq!(first.entries()[0].subject(), "Explain the sample");
    assert_eq!(first.entries()[1].subject(), "Split the workspace");
    assert_eq!(first.entries()[0].author(), AUTHOR);
    assert_eq!(first.entries()[0].authored_at(), AUTHORED_AT);
    assert_eq!(first.entries()[0].short_oid().len(), 7);

    // The next page resumes below the last commit of the first page, so no row
    // is repeated and none is skipped.
    let cursor = first.entries()[1].oid().to_owned();
    let second = read_history(fixture.path(), Some(&cursor), 2).expect("the second page");
    assert_eq!(second.entries().len(), 1);
    assert_eq!(second.entries()[0].subject(), "Open the workspace");
    assert!(!second.has_more());

    // Every page counts the whole history, the commits above and below it
    // included, so a list can be as long as the history before it is read.
    assert_eq!(first.total(), 3);
    assert_eq!(second.total(), 3);
    let one = read_history(fixture.path(), None, 1).expect("a one-commit page");
    assert_eq!(one.total(), 3);
    assert!(one.has_more());

    // Every row's comparison identity is derived from the commit id, so it
    // survives re-reading the history.
    let again = read_history(fixture.path(), None, 2).expect("the first page again");
    assert_eq!(
        again.entries()[0].comparison_id().as_str(),
        format!("git/{}", again.entries()[0].oid())
    );
}

#[test]
fn a_root_commit_is_reviewed_against_the_empty_tree_without_writing_one() {
    let fixture = Fixture::empty();
    let oid = fixture.commit(
        "Open the workspace",
        &[
            Change::Text("Cargo.toml", "[workspace]\nmembers = []\n"),
            Change::Text("src/lib.rs", "pub fn open() {}\n"),
        ],
    );
    assert!(
        !fixture.has_empty_tree_object(),
        "the fixture repository does not contain Git's empty tree"
    );

    let review = read_commit(fixture.path(), &oid.to_string()).expect("the root commit");
    let comparison = review.comparison();
    assert_eq!(comparison.original().label(), "Empty tree");
    assert_eq!(comparison.modified().label(), &oid.to_string()[..7]);
    assert_eq!(comparison.files().len(), 2);
    let manifest = comparison
        .files()
        .iter()
        .find(|file| file.path() == "Cargo.toml")
        .expect("the added manifest");
    assert_eq!(manifest.status(), FileStatus::Added);
    assert!(manifest.original().is_missing());
    assert_eq!(
        manifest
            .modified()
            .version()
            .expect("the committed side")
            .content()
            .as_text(),
        Some("[workspace]\nmembers = []\n")
    );

    assert_eq!(review.metadata().short_id(), &oid.to_string()[..7]);
    assert_eq!(review.metadata().author(), AUTHOR);
    assert_eq!(review.metadata().authored_at(), AUTHORED_AT);
    assert_eq!(review.metadata().subject(), "Open the workspace");
    assert!(
        !fixture.has_empty_tree_object(),
        "reviewing a root commit must not create Git's empty tree object"
    );
}

#[test]
fn a_commit_is_compared_with_its_parent_and_presents_every_changed_file() {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[
            Change::Text("app.txt", "alpha\nbeta\n"),
            Change::Text("notes.txt", "kept as it is\n"),
            Change::Text("gone.txt", "removed later\n"),
            Change::Bytes("image.bin", &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x01, 0x02]),
        ],
    );
    let second = fixture.commit(
        "Split the workspace\n\nAdd the source view and rename the notes.",
        &[
            Change::Text("app.txt", "alpha\nBETA\n"),
            Change::Text("src/view.rs", "pub fn render() {}\n"),
            Change::Delete("gone.txt"),
            Change::Text("notes.txt", "kept as it is, renamed\n"),
            Change::Bytes("image.bin", &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x03]),
        ],
    );

    let review = read_commit(fixture.path(), &second.to_string()).expect("the second commit");
    let comparison = review.comparison();
    assert_eq!(comparison.id().as_str(), format!("git/{second}"));
    assert_eq!(comparison.original().label(), &root.to_string()[..7]);
    assert_eq!(comparison.modified().label(), &second.to_string()[..7]);
    assert_eq!(
        review.metadata().subject(),
        "Split the workspace",
        "the metadata subject is the commit's first line"
    );
    assert_eq!(
        review.metadata().body(),
        "Add the source view and rename the notes.",
        "the body is the rest of the message"
    );

    let file = |path: &str| {
        comparison
            .files()
            .iter()
            .find(|file| file.path() == path)
            .unwrap_or_else(|| {
                panic!(
                    "`{path}` is a changed file; present: {:?}",
                    comparison
                        .files()
                        .iter()
                        .map(|file| file.path().to_owned())
                        .collect::<Vec<_>>()
                )
            })
    };

    // A modified text file carries both real sides.
    let app = file("app.txt");
    assert_eq!(app.status(), FileStatus::Modified);
    assert_eq!(
        app.original()
            .version()
            .expect("the parent side")
            .content()
            .as_text(),
        Some("alpha\nbeta\n")
    );
    assert_eq!(
        app.modified()
            .version()
            .expect("the commit side")
            .content()
            .as_text(),
        Some("alpha\nBETA\n")
    );

    // An added file has no original side, a deleted file no modified side.
    let added = file("src/view.rs");
    assert_eq!(added.status(), FileStatus::Added);
    assert!(added.original().is_missing());
    let deleted = file("gone.txt");
    assert_eq!(deleted.status(), FileStatus::Deleted);
    assert!(deleted.modified().is_missing());

    // A binary file is a real change that no text tool may present as empty:
    // both sides carry their exact bytes as bounded opaque artifacts.
    let binary = file("image.bin");
    assert_eq!(binary.status(), FileStatus::Modified);
    // The fixture wrote 7 bytes to the parent and 6 to the commit.
    for (side, expected) in [
        (
            binary.original(),
            &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x01, 0x02][..],
        ),
        (binary.modified(), &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x03][..]),
    ] {
        let version = side.version().expect("a present side");
        let content = version.content();
        let artifact = content
            .as_artifact()
            .expect("a small binary side is carried as opaque bytes");
        assert_eq!(artifact.media_type(), "application/octet-stream");
        assert_eq!(artifact.schema(), "git/blob");
        assert_eq!(artifact.bytes(), expected);
        assert_eq!(version.mode(), Some("100644"));
        assert!(
            content.as_text().is_none(),
            "binary bytes are never presented as text"
        );
    }
}

#[test]
fn a_merge_is_compared_with_its_explicitly_identified_first_parent() {
    let fixture = Fixture::empty();
    let base = fixture.commit("Open the workspace", &[Change::Text("app.txt", "one\n")]);
    let first = fixture.commit("First side", &[Change::Text("app.txt", "first\n")]);
    // A second parent that is not checked out: the adapter names the first
    // parent, so the second one cannot decide what the comparison shows.
    let second_tree = {
        let mut index = fixture.repository().index().expect("a fixture index");
        let blob = fixture
            .repository()
            .blob(b"second\n")
            .expect("a fixture blob");
        let mut builder = fixture
            .repository()
            .treebuilder(None)
            .expect("a fixture tree builder");
        builder
            .insert("app.txt", blob, 0o100644)
            .expect("a fixture tree entry");
        let tree = builder.write().expect("a fixture tree");
        index.clear().expect("clear the fixture index");
        tree
    };
    let _ = second_tree;
    let second = fixture
        .repository()
        .commit(
            None,
            &fixture_signature(),
            &fixture_signature(),
            "Second side",
            &fixture
                .repository()
                .find_tree(
                    fixture
                        .repository()
                        .treebuilder(None)
                        .expect("a tree builder")
                        .write()
                        .expect("an empty tree"),
                )
                .expect("a tree"),
            &[&fixture
                .repository()
                .find_commit(base)
                .expect("the base commit")],
        )
        .expect("a second parent");

    let merge = fixture.merge(first, second, "Merge the first side");
    let review = read_commit(fixture.path(), &merge.to_string()).expect("the merge commit");
    let comparison = review.comparison();
    assert_eq!(
        comparison.original().label(),
        format!("{} · first parent", &first.to_string()[..7]),
        "a merge says which parent it is compared with"
    );
    // The merge tree is the first parent's, so the merge itself introduces no
    // change: the presentation says so instead of inventing one.
    assert!(
        comparison.files().is_empty(),
        "the merge tree equals its first parent's, so there is nothing to review"
    );
}

/// A merge commit whose tree differs from every one of its parents.
///
/// Each parent lacks something the merge has and keeps something the other
/// parent does not have, so comparing with one parent shows different content
/// than comparing with the other.
struct Divergent {
    base: git2::Oid,
    main_side: git2::Oid,
    side_side: git2::Oid,
    merge: git2::Oid,
}

fn divergent_merge() -> (Fixture, Divergent) {
    let fixture = Fixture::empty();
    let base = fixture.commit("Open the workspace", &[Change::Text("base.txt", "base\n")]);
    let main_side = fixture.commit(
        "Add the main side",
        &[Change::Text("main.txt", "main side\n")],
    );
    // The second parent is written to the object store only, so the checkout
    // stays on `main` and the merge below is what a workspace opening this
    // repository selects first.
    let side_tree = fixture.tree(&[("base.txt", "base\n"), ("side.txt", "side side\n")]);
    let side_side = fixture.commit_tree("Add the side", side_tree, &[base], None);
    // The merge keeps both sides and adds a resolution neither parent has, so
    // it does change something relative to each parent.
    let merge_tree = fixture.tree(&[
        ("base.txt", "base\n"),
        ("main.txt", "main side\n"),
        ("side.txt", "side side\n"),
        ("resolution.txt", "resolution\n"),
    ]);
    let merge = fixture.commit_tree(
        "Merge the side",
        merge_tree,
        &[main_side, side_side],
        Some("HEAD"),
    );
    (
        fixture,
        Divergent {
            base,
            main_side,
            side_side,
            merge,
        },
    )
}

#[test]
fn a_merge_names_every_parent_and_compares_with_its_first_one_by_default() {
    let (fixture, merge) = divergent_merge();
    let short = |oid: &git2::Oid| oid.to_string()[..7].to_owned();
    let review = read_commit(fixture.path(), &merge.merge.to_string()).expect("the merge commit");

    let parents = review.parents();
    assert_eq!(parents.len(), 2, "a merge exposes both of its parents");
    assert_eq!(parents[0].oid(), merge.main_side.to_string());
    assert_eq!(parents[1].oid(), merge.side_side.to_string());
    assert_eq!(parents[0].position(), 1);
    assert_eq!(parents[1].position(), 2);
    assert_eq!(
        parents[0].label(),
        format!("{} · first parent", short(&merge.main_side))
    );
    assert_eq!(
        parents[1].label(),
        format!("{} · second parent", short(&merge.side_side))
    );

    // The default is the first parent, and the review says which parent that is.
    assert_eq!(
        review.baseline().map(|parent| parent.oid().to_owned()),
        Some(merge.main_side.to_string())
    );
    assert_eq!(
        review.comparison().original().label(),
        format!("{} · first parent", short(&merge.main_side))
    );

    // The commit's own identity is its history row, whatever baseline is shown.
    let row = ComparisonId::new(format!("git/{}", merge.merge));
    assert_eq!(review.commit_comparison(), &row);
    assert_eq!(
        review.comparison().id(),
        &row,
        "the default comparison is the commit's own, not a second identity"
    );

    // A single-parent commit and a root commit offer no choice at all, so no
    // surface can present a misleading enabled one.
    let normal = read_commit(fixture.path(), &merge.main_side.to_string()).expect("the main side");
    assert_eq!(normal.parents().len(), 1);
    assert_eq!(normal.parents()[0].label(), short(&merge.base));
    let root = read_commit(fixture.path(), &merge.base.to_string()).expect("the root commit");
    assert!(root.parents().is_empty(), "a root commit has no parent");
    assert!(
        root.baseline().is_none(),
        "a root commit's baseline is the empty tree, not a parent"
    );
    assert_eq!(root.comparison().original().label(), "Empty tree");
}

#[test]
fn choosing_another_merge_parent_compares_against_that_parent_explicitly() {
    let (fixture, merge) = divergent_merge();
    let short = |oid: &git2::Oid| oid.to_string()[..7].to_owned();
    let default = read_commit(fixture.path(), &merge.merge.to_string()).expect("the merge commit");
    let second = read_commit_based(
        fixture.path(),
        &merge.merge.to_string(),
        &ComparisonBase::Parent(default.parents()[1].clone()),
    )
    .expect("the second parent's comparison");

    // The choice is a different comparison, named after the parent it uses, and
    // it is still the same commit's review.
    assert_eq!(
        second.comparison().id().as_str(),
        format!("git/{}/parent/{}", merge.merge, merge.side_side)
    );
    assert_eq!(second.commit_comparison(), default.commit_comparison());
    assert_eq!(
        second.comparison().original().label(),
        format!("{} · second parent", short(&merge.side_side))
    );
    let side_tree = fixture
        .repository()
        .find_commit(merge.side_side)
        .expect("the second parent")
        .tree()
        .expect("its tree")
        .id();
    assert_eq!(
        second.comparison().original().id(),
        &SnapshotId::new(format!("git/tree/{side_tree}")),
        "the original snapshot is the chosen parent's tree"
    );
    assert_eq!(
        second.comparison().modified().id(),
        default.comparison().modified().id(),
        "both comparisons review the same commit"
    );

    // Each parent shows the changes that parent genuinely lacks, with the
    // fixture's literal content.
    let paths = |review: &proofread_git::CommitReview| {
        let mut paths: Vec<String> = review
            .comparison()
            .files()
            .iter()
            .map(|file| file.path().to_owned())
            .collect();
        paths.sort();
        paths
    };
    let added = |review: &proofread_git::CommitReview, path: &str| {
        let file = review
            .comparison()
            .files()
            .iter()
            .find(|file| file.path() == path)
            .unwrap_or_else(|| panic!("`{path}` is one of the changes"));
        assert_eq!(file.status(), FileStatus::Added);
        assert!(file.original().is_missing());
        file.modified()
            .version()
            .expect("the commit side")
            .content()
            .as_text()
            .expect("text")
            .to_owned()
    };
    assert_eq!(
        paths(&default),
        vec!["resolution.txt".to_owned(), "side.txt".to_owned()]
    );
    assert_eq!(added(&default, "side.txt"), "side side\n");
    assert_eq!(added(&default, "resolution.txt"), "resolution\n");
    assert_eq!(
        paths(&second),
        vec!["main.txt".to_owned(), "resolution.txt".to_owned()]
    );
    assert_eq!(added(&second, "main.txt"), "main side\n");
    assert_eq!(added(&second, "resolution.txt"), "resolution\n");
}

#[test]
fn a_parent_a_commit_does_not_have_is_refused_rather_than_substituted() {
    let (fixture, merge) = divergent_merge();
    let normal = read_commit(fixture.path(), &merge.main_side.to_string()).expect("the main side");
    let not_a_parent = normal.parents()[0].clone();
    assert_eq!(not_a_parent.oid(), merge.base.to_string());
    let refusal = read_commit_based(
        fixture.path(),
        &merge.merge.to_string(),
        &ComparisonBase::Parent(not_a_parent.clone()),
    )
    .expect_err("the root commit is not a parent of the merge");
    assert!(
        refusal.message().contains("is not a parent of commit"),
        "the refusal says what the chosen commit is not: {}",
        refusal.message()
    );

    // A root commit has no parent to name, so naming one is refused instead of
    // silently reviewing the empty tree.
    let root = read_commit(fixture.path(), &merge.base.to_string()).expect("the root commit");
    let refusal = read_commit_based(
        fixture.path(),
        &merge.base.to_string(),
        &ComparisonBase::Parent(not_a_parent),
    )
    .expect_err("a root commit has no parent to compare with");
    assert!(
        refusal.message().contains("root commit"),
        "the refusal names the reason: {}",
        refusal.message()
    );
    assert!(
        root.parents().is_empty(),
        "reading it again still reports no parent"
    );
}

#[test]
fn a_commit_is_described_with_its_parents_without_reading_them() {
    let (fixture, merge) = divergent_merge();
    let short = |oid: &git2::Oid| oid.to_string()[..7].to_owned();
    let description =
        describe_commit(fixture.path(), &merge.merge.to_string()).expect("the merge's description");
    assert_eq!(
        description.commit_comparison().as_str(),
        format!("git/{}", merge.merge)
    );
    assert_eq!(description.metadata().subject(), "Merge the side");
    assert_eq!(
        description
            .parents()
            .iter()
            .map(|parent| parent.oid().to_owned())
            .collect::<Vec<_>>(),
        vec![merge.main_side.to_string(), merge.side_side.to_string()]
    );
    assert_eq!(
        description.first_parent().map(ComparisonParent::short_oid),
        Some(short(&merge.main_side).as_str())
    );
    assert_eq!(
        description
            .parent(&merge.side_side.to_string())
            .map(ComparisonParent::label),
        Some(format!("{} · second parent", short(&merge.side_side)))
    );

    // A root commit is described with no parents at all, and a single-parent
    // commit with exactly the one it has.
    let root = describe_commit(fixture.path(), &merge.base.to_string()).expect("the root commit");
    assert!(root.parents().is_empty());
    assert!(root.first_parent().is_none());
    let normal =
        describe_commit(fixture.path(), &merge.main_side.to_string()).expect("the main side");
    assert_eq!(normal.parents().len(), 1);
    assert_eq!(
        normal.first_parent().map(ComparisonParent::oid),
        Some(merge.base.to_string().as_str())
    );
}

#[test]
fn a_missing_unselected_parent_does_not_block_the_readable_baselines() {
    let (fixture, merge) = divergent_merge();
    let short = |oid: &git2::Oid| oid.to_string()[..7].to_owned();
    // The second parent's commit object is gone; the merge still stores its
    // identity, so it can still be named and chosen.
    fixture.remove_loose_object(merge.side_side);

    let first = read_commit(fixture.path(), &merge.merge.to_string())
        .expect("the first parent is readable");
    assert_eq!(first.parents().len(), 2, "both parents are still named");
    assert_eq!(
        first.comparison().original().label(),
        format!("{} · first parent", short(&merge.main_side))
    );

    let refusal = read_commit_based(
        fixture.path(),
        &merge.merge.to_string(),
        &ComparisonBase::Parent(first.parents()[1].clone()),
    )
    .expect_err("the chosen parent's objects are gone");
    assert!(
        refusal.message().contains(&short(&merge.side_side)),
        "the refusal names the parent it could not read: {}",
        refusal.message()
    );

    let description = describe_commit(fixture.path(), &merge.merge.to_string())
        .expect("the commit itself is still readable");
    assert_eq!(description.parents().len(), 2);
}

fn fixture_signature() -> git2::Signature<'static> {
    git2::Signature::new(
        support::AUTHOR,
        support::AUTHOR_MAIL,
        &git2::Time::new(support::AUTHORED_SECONDS, support::AUTHORED_OFFSET_MINUTES),
    )
    .expect("a fixture signature")
}

#[test]
fn reading_a_repository_changes_no_refs_index_head_or_working_file() {
    let fixture = linear();
    let root = fixture.commit("Root only", &[Change::Text("extra.txt", "extra\n")]);
    let head_before = fixture.head_oid();
    let refs_before = fixture.refs();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();
    let empty_tree_before = fixture.has_empty_tree_object();

    // Open, list, and review every commit the workspace can reach.
    let opened = open(fixture.path());
    assert!(matches!(opened, RepositoryOpen::Ready(_)));
    let page = read_history(fixture.path(), None, 10).expect("the history");
    for entry in page.entries() {
        read_commit(fixture.path(), entry.oid()).expect("every listed commit is reviewable");
    }
    read_commit(fixture.path(), &root.to_string()).expect("the newest commit");

    assert_eq!(fixture.head_oid(), head_before, "HEAD is unchanged");
    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.index_bytes(),
        index_before,
        "the index is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(),
        worktree_before,
        "no working file was touched"
    );
    assert_eq!(
        fixture.has_empty_tree_object(),
        empty_tree_before,
        "no object was written by reading"
    );
}

#[test]
fn a_renamed_file_shows_the_path_it_had_on_each_side() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[Change::Text("notes.txt", "alpha\nbeta\ngamma\ndelta\n")],
    );
    let second = fixture.commit(
        "Rename the notes",
        &[
            Change::Delete("notes.txt"),
            Change::Text("journal.txt", "alpha\nbeta\ngamma\ndelta\n"),
        ],
    );
    let review = read_commit(fixture.path(), &second.to_string()).expect("the rename commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| {
            file.original()
                .version()
                .is_some_and(|version| version.path() == "notes.txt")
        })
        .expect("the renamed file keeps the path it had in the parent");
    assert_eq!(file.path(), "journal.txt");
    assert_eq!(
        file.original()
            .version()
            .expect("the parent side")
            .content()
            .as_text(),
        Some("alpha\nbeta\ngamma\ndelta\n")
    );
    assert_eq!(
        file.modified()
            .version()
            .expect("the commit side")
            .content()
            .as_text(),
        Some("alpha\nbeta\ngamma\ndelta\n")
    );
    assert_eq!(
        file.status(),
        FileStatus::Renamed,
        "a rename is a change with two different paths, not an unrelated pair"
    );
    assert!(matches!(
        file.original().version().unwrap().content(),
        Content::Text(_)
    ));
}

/// A pure rename keeps each side's declared content identity and mode, so a
/// presentation can say the content is unchanged instead of drawing an empty
/// diff.
#[test]
fn a_pure_rename_keeps_the_identity_and_mode_of_each_side() {
    let fixture = Fixture::empty();
    let first = fixture.commit(
        "Open the workspace",
        &[Change::Text("notes.txt", "alpha\nbeta\n")],
    );
    let moved = fixture.commit(
        "Rename the notes",
        &[
            Change::Delete("notes.txt"),
            Change::Text("journal.txt", "alpha\nbeta\n"),
        ],
    );

    let review = read_commit(fixture.path(), &moved.to_string()).expect("the rename commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "journal.txt")
        .expect("the renamed file is presented under its new path");
    assert_eq!(file.status(), FileStatus::Renamed);
    let original = file.original().version().expect("the parent side");
    let modified = file.modified().version().expect("the commit side");
    assert_eq!(original.path(), "notes.txt");
    assert_eq!(modified.path(), "journal.txt");
    assert_eq!(original.mode(), Some("100644"));
    assert_eq!(modified.mode(), Some("100644"));
    assert_eq!(
        original.identity(),
        modified.identity(),
        "a pure rename keeps the blob's identity on both sides"
    );
    assert_eq!(
        original.identity(),
        Some(blob_id(&fixture, first, "notes.txt").as_str()),
        "the identity is the blob object the parent tree holds"
    );
}

/// A small binary blob is an approved opaque artifact: its exact bytes are
/// carried with the generic source media the adapter declares, so a
/// specialized tool can parse its own format from real repository content.
#[test]
fn a_small_binary_blob_is_carried_as_opaque_approved_bytes() {
    let fixture = Fixture::empty();
    // PRR1 version 1 with two length-prefixed fields: a NUL byte makes Git treat
    // it as binary, exactly like the fixture's own record format.
    let original: &[u8] = b"PRR1\x01\x02\x00\x03one\x01\x00";
    let modified: &[u8] = b"PRR1\x01\x02\x00\x03one\x01\x02two";
    fixture.commit(
        "Add the record",
        &[Change::Bytes("fixtures/state.record", original)],
    );
    let second = fixture.commit(
        "Update the record",
        &[Change::Bytes("fixtures/state.record", modified)],
    );

    let review = read_commit(fixture.path(), &second.to_string()).expect("the record commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "fixtures/state.record")
        .expect("the record is a changed file");
    assert_eq!(file.status(), FileStatus::Modified);
    for (side, expected) in [(file.original(), original), (file.modified(), modified)] {
        let version = side.version().expect("a present side");
        let artifact = version
            .content()
            .as_artifact()
            .expect("a small binary blob is carried as opaque bytes");
        assert_eq!(artifact.media_type(), "application/octet-stream");
        assert_eq!(artifact.schema(), "git/blob");
        assert_eq!(artifact.bytes(), expected, "the exact repository bytes");
        assert_eq!(version.mode(), Some("100644"));
    }
    assert_ne!(
        file.original().version().unwrap().identity(),
        file.modified().version().unwrap().identity(),
        "the two recorded blobs are different objects"
    );
}

/// A binary blob over the artifact bound is described with its real size
/// instead of being carried as bytes no tool could be given.
#[test]
fn a_binary_blob_over_the_artifact_bound_is_described_with_its_real_size() {
    let fixture = Fixture::empty();
    let big: &'static [u8] = Box::leak(
        std::iter::repeat_n(0u8, proofread_comparison::MAX_ARTIFACT_SIDE_BYTES + 1)
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );
    let second = fixture.commit("Add a binary", &[Change::Bytes("image.bin", big)]);

    let review = read_commit(fixture.path(), &second.to_string()).expect("the binary commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "image.bin")
        .expect("the binary is a changed file");
    let content = file
        .modified()
        .version()
        .expect("the commit side")
        .content();
    let unloaded = content
        .as_unloaded()
        .expect("a binary over the artifact bound is described, not carried");
    assert_eq!(
        unloaded.size(),
        Some(big.len() as u64),
        "the description reports the object's real size"
    );
    assert!(content.as_artifact().is_none(), "no truncated bytes");
}

/// A binary candidate pair the adapter may not load to guess a rename.
///
/// Rename detection is a content-similarity pass inside libgit2: it reads the
/// full blobs of added and deleted candidates (the diff's read cap and binary
/// flag do not bound it) and only skips pairs whose declared sizes differ by
/// more than a factor of eight. A deleted 600 KiB blob and a similar-sized
/// added one would therefore both be materialized. The adapter asks for
/// similarity only when every candidate is within the content bound it reads
/// anyway; otherwise it asks for exact object matches only, so the pair is an
/// honest delete plus add rather than a guessed rename.
#[test]
fn a_large_binary_pair_is_not_guessed_to_be_a_rename() {
    let fixture = Fixture::empty();
    let mut first = String::new();
    for line in 0..40_000 {
        first.push_str(&format!("record {line:06}: an unchanged body line\n"));
    }
    let second = format!(
        "{}record 999999: the only edited line\n",
        &first[..first.len() - 46]
    );
    assert!(first.len() > proofread_git::MAX_TEXT_SIDE_BYTES);
    assert!(second.len() > proofread_git::MAX_TEXT_SIDE_BYTES);
    fixture.commit(
        "Add the large record",
        &[Change::OwnedText("records/old.bin", first.clone())],
    );
    let head = fixture.commit(
        "Replace the large record",
        &[
            Change::Delete("records/old.bin"),
            Change::OwnedText("records/new.bin", second.clone()),
        ],
    );

    let review = read_commit(fixture.path(), &head.to_string()).expect("the replacement commit");
    let paths: Vec<&str> = review
        .comparison()
        .files()
        .iter()
        .map(|file| file.path())
        .collect();
    assert_eq!(
        paths,
        vec!["records/new.bin", "records/old.bin"],
        "the two large blobs are separate added and deleted files"
    );
    for file in review.comparison().files() {
        assert_ne!(
            file.status(),
            FileStatus::Renamed,
            "a rename is not guessed from unloaded content: {file:?}"
        );
    }
    let added = &review.comparison().files()[0];
    assert_eq!(added.status(), FileStatus::Added);
    let unloaded = added
        .modified()
        .version()
        .expect("the added side")
        .content()
        .as_unloaded()
        .expect("an over-bound side stays described, not loaded");
    assert_eq!(unloaded.size(), Some(second.len() as u64));
    let deleted = &review.comparison().files()[1];
    assert_eq!(deleted.status(), FileStatus::Deleted);
    assert!(deleted.modified().is_missing());
}

/// An object-identical rename of a large blob is still recognised, without
/// reading it: libgit2 compares object ids before it would compute similarity.
#[test]
fn an_exact_large_rename_is_recognised_without_reading_the_blob() {
    let fixture = Fixture::empty();
    let blob: &'static [u8] = Box::leak(
        std::iter::repeat_n(b'\0', 600 * 1024)
            .chain(b"PRR1".iter().copied())
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );
    fixture.commit(
        "Add the large blob",
        &[Change::Bytes("records/old.bin", blob)],
    );
    let head = fixture.commit(
        "Move the large blob",
        &[
            Change::Delete("records/old.bin"),
            Change::Bytes("records/moved.bin", blob),
        ],
    );

    let review = read_commit(fixture.path(), &head.to_string()).expect("the rename commit");
    assert_eq!(review.comparison().files().len(), 1, "one moved file");
    let file = &review.comparison().files()[0];
    assert_eq!(file.status(), FileStatus::Renamed);
    assert_eq!(file.path(), "records/moved.bin");
    let original = file.original().version().expect("the parent side");
    let modified = file.modified().version().expect("the commit side");
    assert_eq!(original.path(), "records/old.bin");
    assert_eq!(modified.path(), "records/moved.bin");
    assert_eq!(
        original.identity(),
        modified.identity(),
        "an exact rename keeps one object id on both sides"
    );
    let unloaded = modified
        .content()
        .as_unloaded()
        .expect("a 600 KiB side is described, not read");
    assert_eq!(unloaded.size(), Some(blob.len() as u64));
}

/// A small rename whose text also changed is still detected by similarity.
#[test]
fn a_small_rename_with_edits_is_recognised_with_both_sides() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[Change::Text(
            "notes.txt",
            "alpha\nbeta\ngamma\ndelta\nepsilon\n",
        )],
    );
    let head = fixture.commit(
        "Move and revise the notes",
        &[
            Change::Delete("notes.txt"),
            Change::Text("journal.txt", "alpha\nbeta\ngamma\ndelta\nEPSILON\n"),
        ],
    );

    let review = read_commit(fixture.path(), &head.to_string()).expect("the moved commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "journal.txt")
        .expect("the moved file is presented under its new path");
    assert_eq!(
        file.status(),
        FileStatus::Renamed,
        "a small rename with an edited line is still a rename"
    );
    let original = file.original().version().expect("the parent side");
    let modified = file.modified().version().expect("the commit side");
    assert_eq!(original.path(), "notes.txt");
    assert_eq!(
        original.content().as_text(),
        Some("alpha\nbeta\ngamma\ndelta\nepsilon\n")
    );
    assert_eq!(
        modified.content().as_text(),
        Some("alpha\nbeta\ngamma\ndelta\nEPSILON\n")
    );
}

/// The replacement case named in review: an old path whose content is taken
/// from another file while that other file is deleted.
///
/// Observed through the production `read_commit` (default flags, no rewrite or
/// rename-from-rewrite detection): a tree-to-tree diff has one delta per path,
/// so this is a modified path plus a deleted file, not a "delete X" with a
/// "rename Y→X" beside it. Their identities differ and no row is a rename.
#[test]
fn a_replaced_path_and_a_deleted_file_stay_distinct_rows() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[
            Change::Text("records/state.record", "version one\n"),
            Change::Text("records/old.record", "version zero\n"),
        ],
    );
    let head = fixture.commit(
        "Replace the state",
        &[
            Change::Text("records/state.record", "version zero\n"),
            Change::Delete("records/old.record"),
        ],
    );
    let review = read_commit(fixture.path(), &head.to_string()).expect("the commit");
    let comparison = review.comparison();
    assert_eq!(comparison.files().len(), 2);
    let row = |path: &str| {
        comparison
            .files()
            .iter()
            .find(|file| file.path() == path)
            .unwrap_or_else(|| panic!("`{path}` is a row"))
    };
    let state = row("records/state.record");
    assert_eq!(state.status(), FileStatus::Modified);
    let old = row("records/old.record");
    assert_eq!(old.status(), FileStatus::Deleted);
    assert_ne!(state.id(), old.id(), "two rows are two identities");
    assert_eq!(comparison.file(state.id()), Some(state));
    assert_eq!(comparison.file(old.id()), Some(old));
}

/// A rename between raw paths that are not valid UTF-8 is presented as a
/// rename, with two distinct lossless paths.
///
/// Git paths are bytes; `0xfe` and `0xfd` are not valid UTF-8, so a lossy text
/// conversion would render both the same and the change would look like an
/// unchanged file. The adapter escapes each invalid byte (`\\NNN`), so the two
/// paths are distinct, the row is a rename, and the file identities stay unique.
#[test]
fn a_raw_path_rename_keeps_lossless_distinct_display_paths() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[
            Change::RawPath(b"records/x\xff.record", b"a deleted record\n"),
            Change::RawPath(b"records/x\xfe.record", b"moved bytes\n"),
        ],
    );
    let head = fixture.commit(
        "Move one raw record",
        &[
            Change::DeleteRawPath(b"records/x\xff.record"),
            Change::DeleteRawPath(b"records/x\xfe.record"),
            Change::RawPath(b"records/x\xfd.record", b"moved bytes\n"),
        ],
    );
    let review = read_commit(fixture.path(), &head.to_string()).expect("the commit");
    let comparison = review.comparison();
    assert_eq!(comparison.files().len(), 2, "one deleted, one renamed");
    let deleted = comparison
        .files()
        .iter()
        .find(|file| file.status() == FileStatus::Deleted)
        .expect("the deleted record is a row");
    let renamed = comparison
        .files()
        .iter()
        .find(|file| file.status() == FileStatus::Renamed)
        .expect("the moved record is presented as a rename");
    assert_eq!(
        deleted.path(),
        "records/x\\377.record",
        "an invalid byte is escaped as three octal digits"
    );
    let original = renamed.original().version().expect("the parent side");
    let modified = renamed.modified().version().expect("the new side");
    assert_eq!(original.path(), "records/x\\376.record");
    assert_eq!(modified.path(), "records/x\\375.record");
    assert_ne!(
        original.path(),
        modified.path(),
        "a rename names the path it had and the path it has"
    );
    assert_eq!(
        original.identity(),
        modified.identity(),
        "the moved content is one object on both sides"
    );
    assert_eq!(original.content().as_text(), Some("moved bytes\n"));
    assert_eq!(modified.content().as_text(), Some("moved bytes\n"));
    assert_ne!(deleted.id(), renamed.id());
    assert_eq!(comparison.file(deleted.id()), Some(deleted));
    assert_eq!(comparison.file(renamed.id()), Some(renamed));
}

/// A path that merely looks like an escape is not one.
///
/// `records/x\376.record` (a literal backslash and digits) and `records/x\xfe.record`
/// (one invalid byte) must stay distinguishable in the display form, or the
/// escape could be confused with a real path and two files could share a label.
#[test]
fn an_escape_looking_path_stays_distinct_from_an_invalid_byte() {
    let fixture = Fixture::empty();
    let head = fixture.commit(
        "Add two look-alike records",
        &[
            Change::RawPath(br"records/x\376.record", b"literal escape name\n"),
            Change::RawPath(b"records/x\xfe.record", b"invalid byte name\n"),
        ],
    );
    let review = read_commit(fixture.path(), &head.to_string()).expect("the commit");
    let comparison = review.comparison();
    assert_eq!(comparison.files().len(), 2);
    let literal = comparison
        .files()
        .iter()
        .find(|file| file.path().contains("\\\\376"))
        .expect("the literal escape name is escaped once more");
    let invalid = comparison
        .files()
        .iter()
        .find(|file| file.path().contains("\\376") && file.id() != literal.id())
        .expect("the invalid byte is written as its octal escape");
    assert_eq!(literal.path(), "records/x\\\\376.record");
    assert_eq!(invalid.path(), "records/x\\376.record");
    assert_ne!(literal.path(), invalid.path());
    assert_ne!(literal.id(), invalid.id());
    assert_eq!(comparison.file(literal.id()), Some(literal));
    assert_eq!(comparison.file(invalid.id()), Some(invalid));
}

/// The rename preflight visits every candidate, including one that sorts last.
///
/// The preflight is a single pass over the diff's deltas: one added or deleted
/// side over the content bound makes the whole commit exact-only. This fixture
/// puts an oversized candidate after many small added/deleted ones, and a small
/// rename with edits before it. If the pass skipped or re-indexed its iterator,
/// the tail candidate would be missed, content similarity would run, and the
/// small moved note would be reported as a rename. It is reported as a delete
/// plus an add, and every row is present.
#[test]
fn the_rename_preflight_sees_a_candidate_that_sorts_last() {
    let fixture = Fixture::empty();
    let mut root = Vec::new();
    for name in ["one", "two", "three", "four", "five", "six"] {
        root.push(format!("a/{name}.txt"));
    }
    let body = "unchanged body line\n";
    let mut root_changes: Vec<Change> = Vec::new();
    let mut moved_changes: Vec<Change> = Vec::new();
    for path in &root {
        let leaked: &'static str = Box::leak(path.clone().into_boxed_str());
        root_changes.push(Change::Text(leaked, body));
        let new_path: &'static str = Box::leak(path.replacen("a/", "b/", 1).into_boxed_str());
        moved_changes.push(Change::Delete(leaked));
        moved_changes.push(Change::Text(new_path, body));
    }
    let mut first = root_changes;
    first.push(Change::Text(
        "src/note.txt",
        "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    ));
    fixture.commit("Open the workspace", &first);

    let mut oversized = String::new();
    for line in 0..40_000 {
        oversized.push_str(&format!("record {line:06}: a changed body line\n"));
    }
    assert!(oversized.len() > proofread_git::MAX_TEXT_SIDE_BYTES);
    let mut second = moved_changes;
    second.push(Change::Delete("src/note.txt"));
    second.push(Change::Text(
        "src/moved.txt",
        "alpha\nbeta\ngamma\ndelta\nEPSILON\n",
    ));
    second.push(Change::OwnedText("zzz/oversized.bin", oversized.clone()));
    let head = fixture.commit("Rearrange and grow", &second);

    let review = read_commit(fixture.path(), &head.to_string()).expect("the commit");
    let comparison = review.comparison();
    assert_eq!(
        comparison.files().len(),
        6 + 2 + 1,
        "six exact renames, the moved note as two rows, and the oversized add"
    );
    let row = |path: &str| {
        comparison
            .files()
            .iter()
            .find(|file| file.path() == path)
            .unwrap_or_else(|| {
                panic!(
                    "`{path}` is a row; present: {:?}",
                    comparison
                        .files()
                        .iter()
                        .map(|file| file.path().to_owned())
                        .collect::<Vec<_>>()
                )
            })
    };
    for name in ["one", "two", "three", "four", "five", "six"] {
        assert_eq!(
            row(&format!("b/{name}.txt")).status(),
            FileStatus::Renamed,
            "an object-identical rename is still recognised in an exact-only commit"
        );
    }
    assert_eq!(
        row("src/note.txt").status(),
        FileStatus::Deleted,
        "the edited rename is not detected once any candidate is unbounded"
    );
    assert_eq!(row("src/moved.txt").status(), FileStatus::Added);
    let big = row("zzz/oversized.bin");
    assert_eq!(big.status(), FileStatus::Added);
    let unloaded = big
        .modified()
        .version()
        .expect("the added side")
        .content()
        .as_unloaded()
        .expect("an over-bound side stays described");
    assert_eq!(unloaded.size(), Some(oversized.len() as u64));
    assert!(
        comparison
            .files()
            .iter()
            .all(|file| file.status() != FileStatus::Modified
                && !(file.status() == FileStatus::Renamed && file.path() == "src/moved.txt")),
        "no row claims the small edited rename"
    );
}

/// The object id of `path` in `commit`'s tree.
fn blob_id(fixture: &Fixture, commit: git2::Oid, path: &str) -> String {
    fixture
        .repository()
        .find_commit(commit)
        .expect("a fixture commit")
        .tree()
        .expect("a fixture tree")
        .get_path(std::path::Path::new(path))
        .expect("the fixture path")
        .id()
        .to_string()
}

/// A commit that changes only a file's mode is a real change, not a file that
/// did not change: the two sides hold the same blob and differ in the mode the
/// tree records.
#[test]
fn a_mode_only_change_keeps_the_content_and_reports_both_modes() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[Change::Text("tool.sh", "#!/bin/sh\necho hi\n")],
    );
    let second = fixture.commit("Make the tool executable", &[Change::Executable("tool.sh")]);

    let review = read_commit(fixture.path(), &second.to_string()).expect("the mode commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "tool.sh")
        .unwrap_or_else(|| {
            panic!(
                "a mode-only change is a changed file; present: {:?}",
                review
                    .comparison()
                    .files()
                    .iter()
                    .map(|file| file.path().to_owned())
                    .collect::<Vec<_>>()
            )
        });
    assert_eq!(file.status(), FileStatus::ModeChanged);
    let original = file.original().version().expect("the parent side");
    let modified = file.modified().version().expect("the commit side");
    assert_eq!(original.mode(), Some("100644"));
    assert_eq!(modified.mode(), Some("100755"));
    assert_eq!(
        original.identity(),
        modified.identity(),
        "the same blob is recorded on both sides"
    );
    assert_eq!(original.content().as_text(), Some("#!/bin/sh\necho hi\n"));
    assert_eq!(modified.content().as_text(), Some("#!/bin/sh\necho hi\n"));
}

/// A large text file whose size the delta itself does not report yet.
///
/// The review bound is applied to the object header, so a 600 KiB text file is
/// described with its real size instead of being read into a text side.
#[test]
fn a_text_side_over_the_read_cap_is_described_with_its_real_size() {
    let fixture = Fixture::empty();
    let big = format!("{}\n", "x".repeat(600 * 1024));
    assert!(
        big.len() > proofread_git::MAX_TEXT_SIDE_BYTES,
        "the fixture is over the bound"
    );
    let oid = fixture.commit(
        "Add a large note",
        &[Change::Text(
            "big.txt",
            Box::leak(big.clone().into_boxed_str()),
        )],
    );

    let review = read_commit(fixture.path(), &oid.to_string()).expect("the commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "big.txt")
        .expect("the large file is a changed file");
    let modified = file
        .modified()
        .version()
        .expect("the committed side")
        .content();
    let unloaded = modified
        .as_unloaded()
        .expect("a side over the bound is described, not loaded");
    assert_eq!(
        unloaded.size(),
        Some(big.len() as u64),
        "the description reports the object's real size, not the delta's placeholder"
    );
    assert_eq!(unloaded.schema(), "git/blob");
    assert!(
        modified.as_text().is_none(),
        "the large side is never materialized as text"
    );
}

/// A *modified* large text file is bounded too.
///
/// A delta for a modified file reports no size at all in a tree-to-tree diff
/// (sizes are only resolved for added, deleted, or similarity-matched entries),
/// so a guard that trusted the delta would load the whole blob. Both sides here
/// are over the cap and both must be described with their own real size.
#[test]
fn a_modified_side_over_the_read_cap_is_described_with_its_real_size() {
    let fixture = Fixture::empty();
    let first = format!("{}\n", "a".repeat(600 * 1024));
    let second = format!("{}\n", "b".repeat(700 * 1024));
    fixture.commit(
        "Add a large note",
        &[Change::OwnedText("big.txt", first.clone())],
    );
    let modified = fixture.commit(
        "Rewrite the large note",
        &[Change::OwnedText("big.txt", second.clone())],
    );

    let review = read_commit(fixture.path(), &modified.to_string()).expect("the commit");
    let file = review
        .comparison()
        .files()
        .iter()
        .find(|file| file.path() == "big.txt")
        .expect("the large file is a modified file");
    assert_eq!(file.status(), FileStatus::Modified);
    for (side, expected) in [
        (file.original(), first.len()),
        (file.modified(), second.len()),
    ] {
        let content = side.version().expect("a present side").content();
        let unloaded = content
            .as_unloaded()
            .expect("a side over the cap is described, not loaded");
        assert_eq!(
            unloaded.size(),
            Some(expected as u64),
            "the description reports the object's real size on the modified path"
        );
        assert!(
            content.as_text().is_none(),
            "a side over the cap is never materialized as text"
        );
    }
}

/// A changed file whose object cannot be read reports no size at all.
#[test]
fn a_side_whose_object_cannot_be_read_claims_no_size() {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[Change::Text("data.txt", "payload\n")],
    );
    let second = fixture.commit(
        "Change the payload",
        &[Change::Text("data.txt", "changed\n")],
    );
    // Remove both blob objects for `data.txt` from the object store, leaving the
    // commits and trees intact: the file is a real change whose content no
    // longer exists.
    let tree = fixture
        .repository()
        .find_commit(second)
        .expect("the commit")
        .tree()
        .expect("the tree");
    for entry in tree.iter() {
        let path = fixture.repository().find_blob(entry.id()).expect("a blob");
        let _ = path;
        let loose = fixture
            .repository()
            .path()
            .join("objects")
            .join(&entry.id().to_string()[..2])
            .join(&entry.id().to_string()[2..]);
        std::fs::remove_file(loose).expect("remove a loose object");
    }
    let _ = root;

    let review = read_commit(fixture.path(), &second.to_string()).expect("the commit");
    let file = &review.comparison().files()[0];
    let modified = file.modified().version().expect("a present side").content();
    let unloaded = modified
        .as_unloaded()
        .expect("an unreadable side is described, not loaded");
    assert_eq!(
        unloaded.schema(),
        "git/blob/unreadable",
        "the description says why the content is missing"
    );
    assert_eq!(
        unloaded.size(),
        None,
        "an unreadable object must not claim 0 bytes"
    );
}

/// A repository whose `HEAD` cannot be read is a failure, not an empty history.
#[test]
fn a_corrupt_head_is_reported_instead_of_an_empty_history() {
    let fixture = linear();
    std::fs::write(fixture.repository().path().join("HEAD"), "not a ref\n")
        .expect("corrupt the fixture HEAD");

    match open(fixture.path()) {
        RepositoryOpen::Unusable { problem, .. } => assert!(
            problem.contains("HEAD"),
            "the failure names what could not be read: {problem}"
        ),
        other => panic!("a corrupt HEAD is not an empty repository: {other:?}"),
    }
    let problem = read_history(fixture.path(), None, 10)
        .expect_err("a corrupt HEAD cannot produce a page of history");
    assert!(
        problem.message().contains("HEAD"),
        "the read failure names HEAD: {}",
        problem.message()
    );
}

/// Two checkouts of one repository share its identity and keep their own paths.
#[test]
fn a_linked_worktree_reports_the_shared_repository_identity() {
    let fixture = linear();
    // The linked checkout lives in its own temporary directory: the fixture is
    // a throwaway repository, and two tests must never share a worktree path.
    let checkout = tempfile::TempDir::new().expect("a temporary checkout directory");
    let linked = checkout.path().join("linked");
    // A linked worktree owns a branch no other checkout has, so the fixture
    // creates one at the same commit before adding the worktree.
    let head = fixture
        .repository()
        .head()
        .expect("a head")
        .peel_to_commit()
        .expect("a commit");
    fixture
        .repository()
        .branch("linked", &head, false)
        .expect("a branch for the linked worktree");
    let mut options = git2::WorktreeAddOptions::new();
    let reference = fixture
        .repository()
        .find_reference("refs/heads/linked")
        .expect("the linked branch");
    options.reference(Some(&reference));
    fixture
        .repository()
        .worktree("linked", &linked, Some(&options))
        .expect("create a linked worktree");

    let main = open(fixture.path());
    let worktree = open(&linked);
    let (RepositoryOpen::Ready(main), RepositoryOpen::Ready(worktree)) = (main, worktree) else {
        panic!("both checkouts open as the same repository");
    };
    assert_eq!(
        main.id(),
        worktree.id(),
        "linked worktrees share one repository identity"
    );
    assert_eq!(worktree.path(), linked.as_path());
    assert_eq!(
        worktree.workdir(),
        Some(linked.as_path()),
        "the checkout is named separately from the repository"
    );
    assert_ne!(main.path(), worktree.path());
}

/// The names a row's refs are shown under, most local first.
fn ref_names(entry: &proofread_git::HistoryEntry) -> Vec<String> {
    entry
        .refs()
        .iter()
        .map(|reference| reference.name().to_owned())
        .collect()
}

/// The history covers every tip that is already on disk, with its real topology.
///
/// `HEAD`, a local branch and a cached remote-tracking ref are three different
/// starting points. The graph must show all of them — merges included — without
/// asking any remote for anything, and each row states its own parents so the
/// workspace can draw the topology rather than a straight line.
#[test]
fn a_tag_labels_the_commit_it_names_and_reaches_history_no_branch_holds() {
    let fixture = Fixture::empty();
    let root = fixture.commit("Start", &[Change::Text("a.txt", "a\n")]);
    let head = fixture.commit("Continue", &[Change::Text("a.txt", "b\n")]);
    let repository = fixture.repository();
    let signature = git2::Signature::now("Ada Lovelace", "ada@example.com").expect("a signature");
    // A lightweight tag names the commit directly; an annotated tag names a tag
    // object that names it.
    repository
        .reference("refs/tags/v0.1", root, false, "a lightweight tag")
        .expect("a lightweight tag");
    repository
        .tag(
            "v0.2",
            &repository.find_object(head, None).expect("the head commit"),
            &signature,
            "Release 0.2",
            false,
        )
        .expect("an annotated tag");
    // A commit only a tag holds is still part of the history on disk.
    let tree = repository
        .find_commit(root)
        .expect("the root commit")
        .tree()
        .expect("its tree");
    let tagged_only = repository
        .commit(
            None,
            &signature,
            &signature,
            "Tagged only",
            &tree,
            &[&repository.find_commit(root).expect("the root commit")],
        )
        .expect("a commit no branch holds");
    repository
        .reference(
            "refs/tags/hotfix",
            tagged_only,
            false,
            "a tag off to the side",
        )
        .expect("a tag on the side commit");

    let page = read_history(fixture.path(), None, 20).expect("the whole history");
    let row = |oid: git2::Oid| {
        let oid = oid.to_string();
        page.entries()
            .iter()
            .find(|entry| entry.oid() == oid)
            .unwrap_or_else(|| panic!("commit {oid} is part of the history"))
    };
    assert_eq!(ref_names(row(root)), ["refs/tags/v0.1"]);
    assert_eq!(
        ref_names(row(head)),
        ["refs/heads/main", "refs/tags/v0.2"],
        "an annotated tag is listed under the commit it peels to"
    );
    assert_eq!(ref_names(row(tagged_only)), ["refs/tags/hotfix"]);
    let tag = &row(head).refs()[1];
    assert_eq!(tag.kind(), proofread_git::RefKind::Tag);
    assert_eq!(tag.display(), "v0.2", "a tag is shown without its prefix");
}

#[test]
fn the_history_covers_head_local_branches_and_remote_tracking_refs() {
    let fixture = Fixture::empty();
    let root = fixture.commit("Open the workspace", &[Change::Text("app.txt", "one\n")]);
    let main = fixture.commit("Add the graph", &[Change::Text("app.txt", "two\n")]);
    // A local branch with a commit of its own, not reachable from `main` until
    // the merge below.
    let root_commit = fixture
        .repository()
        .find_commit(root)
        .expect("the root commit");
    fixture
        .repository()
        .reference("refs/heads/topic", root, true, "a local branch")
        .expect("create the topic branch");
    let _ = root_commit;
    let topic = fixture.commit_on(
        "refs/heads/topic",
        "Try a lane",
        &[Change::Text("lane.txt", "topic\n")],
    );
    // A commit that exists only as a cached remote-tracking ref: no fetch, no
    // local tracking branch, but the history on disk contains it.
    fixture
        .repository()
        .reference(
            "refs/remotes/origin/release",
            root,
            true,
            "a cached remote ref",
        )
        .expect("create the cached remote ref");
    let released = fixture.commit_on(
        "refs/remotes/origin/release",
        "Cached release",
        &[Change::Text("release.txt", "released\n")],
    );
    let merge = fixture.merge_on("refs/heads/main", main, topic, "Merge the lane");

    let page = read_history(fixture.path(), None, 20).expect("the whole history");
    assert!(!page.has_more(), "one page holds every commit");

    let row = |oid: git2::Oid| {
        let oid = oid.to_string();
        page.entries()
            .iter()
            .find(|entry| entry.oid() == oid)
            .unwrap_or_else(|| panic!("commit {oid} is part of the history"))
    };

    // The merge names both parents, first parent first, so the graph can draw
    // the edge that a straight line would lose.
    assert_eq!(
        row(merge).parents(),
        [main.to_string(), topic.to_string()],
        "a merge reports its parents in order"
    );
    assert_eq!(
        row(main).parents(),
        [root.to_string()],
        "an ordinary commit reports its one parent"
    );
    assert!(
        row(root).parents().is_empty(),
        "a root commit has no parent to draw an edge to"
    );

    // Every tip is a row of the graph and says which full ref names it.
    assert_eq!(ref_names(row(merge)), ["refs/heads/main"]);
    assert_eq!(ref_names(row(topic)), ["refs/heads/topic"]);
    assert_eq!(ref_names(row(released)), ["refs/remotes/origin/release"]);
    assert!(
        ref_names(row(root)).is_empty(),
        "a commit nothing points at carries no ref label"
    );
    assert_eq!(
        row(released).refs()[0].kind(),
        proofread_git::RefKind::RemoteTracking,
        "a cached remote-tracking ref is not a local branch"
    );
    assert_eq!(
        row(topic).refs()[0].kind(),
        proofread_git::RefKind::LocalBranch
    );

    // The repository's refs are listed with their targets, so navigating to a
    // tip does not need to have read its page yet.
    let tips = page.ref_tips();
    let tip = |name: &str| {
        tips.iter()
            .find(|tip| tip.name() == name)
            .unwrap_or_else(|| panic!("{name} is one of the repository's refs"))
    };
    assert_eq!(tip("refs/heads/main").oid(), merge.to_string());
    assert_eq!(tip("refs/heads/topic").oid(), topic.to_string());
    assert_eq!(
        tip("refs/remotes/origin/release").oid(),
        released.to_string()
    );
    assert_eq!(
        tip("refs/heads/main").display(),
        "main",
        "a local branch is shown without its prefix"
    );
    assert_eq!(
        tip("refs/remotes/origin/release").display(),
        "origin/release",
        "a remote-tracking branch keeps its remote's name"
    );

    // Reading the graph changes nothing in the repository.
    assert_eq!(
        fixture
            .repository()
            .head()
            .expect("a head")
            .target()
            .expect("a head target"),
        merge,
        "the checked-out branch is unchanged"
    );
    assert!(
        fixture
            .repository()
            .find_reference("refs/heads/origin/release")
            .is_err(),
        "a remote-tracking ref never becomes a local branch"
    );
}

/// What `nearby` offers, as `(name, path)` pairs, or `None` for nothing.
fn offered(nearby: Option<Nearby>) -> Option<(&'static str, Vec<(String, std::path::PathBuf)>)> {
    let pairs = |repositories: &[proofread_git::NearbyRepository]| {
        repositories
            .iter()
            .map(|repository| {
                (
                    repository.name().to_owned(),
                    repository.path().to_path_buf(),
                )
            })
            .collect::<Vec<_>>()
    };
    match nearby? {
        Nearby::Inside(repository) => Some(("inside", pairs(&[repository]))),
        Nearby::Holds(repositories) => Some(("holds", pairs(&repositories))),
        _ => panic!("an unknown kind of neighbour"),
    }
}

#[test]
fn a_folder_inside_a_repository_offers_that_repository() {
    let fixture = linear();
    let deep = fixture.path().join("src/deep");
    std::fs::create_dir_all(&deep).expect("make a folder in the checkout");
    let name = fixture
        .path()
        .file_name()
        .expect("a folder name")
        .to_string_lossy()
        .into_owned();
    let expected = Some(("inside", vec![(name, fixture.path().to_path_buf())]));
    assert_eq!(offered(nearby(&deep)), expected);
    // Its own Git folder lies inside the checkout too.
    assert_eq!(offered(nearby(fixture.path().join(".git"))), expected);
}

#[test]
fn a_folder_of_repositories_offers_those_one_level_down_by_name() {
    let folder = tempfile::TempDir::new().expect("a temporary directory");
    for name in ["beta", "Alpha", ".hidden", "plain/nested"] {
        let path = folder.path().join(name);
        std::fs::create_dir_all(&path).expect("make a folder");
        if name != "plain/nested" {
            git2::Repository::init(&path).expect("a new repository");
        }
    }
    git2::Repository::init(folder.path().join("plain/nested")).expect("a nested repository");
    std::fs::write(folder.path().join("notes.txt"), "a file\n").expect("write a file");
    assert_eq!(
        offered(nearby(folder.path())),
        Some((
            "holds",
            vec![
                ("Alpha".to_owned(), folder.path().join("Alpha")),
                ("beta".to_owned(), folder.path().join("beta")),
            ]
        )),
        "hidden folders, files and repositories two levels down are not offered"
    );
}

#[test]
fn a_folder_with_no_repository_near_it_offers_nothing() {
    let folder = tempfile::TempDir::new().expect("a temporary directory");
    std::fs::create_dir_all(folder.path().join("plain")).expect("make a folder");
    assert_eq!(offered(nearby(folder.path())), None);
    assert_eq!(
        offered(nearby(folder.path().join("missing"))),
        None,
        "a path that names no folder has no neighbours"
    );
}

#[test]
fn a_repository_on_another_host_is_named_by_the_host_and_never_equals_a_local_one() {
    let fixture = linear();
    let local = open(fixture.path());
    let remote = open(fixture.path()).on_host("dev");
    let (Some(local), Some(remote)) = (local.summary(), remote.summary()) else {
        panic!("both open");
    };
    assert_eq!(
        remote.id().as_str(),
        format!("ssh://dev{}", local.id().as_str()),
        "the host, then the shared Git directory there"
    );
    assert_ne!(remote.id(), local.id());
    assert_eq!(remote.id().host(), Some("dev"));
    assert_eq!(local.id().host(), None);
    assert_eq!(remote.path(), local.path(), "the path stays the one there");
}

#[test]
fn an_identity_that_is_not_an_absolute_path_is_not_taken_from_a_peer() {
    let fixture = linear();
    let RepositoryOpen::Ready(summary) = open(fixture.path()) else {
        panic!("a repository");
    };
    // What a hostile peer would send: an identity that already names a host.
    let mut json = serde_json::to_value(&summary).expect("a summary");
    json["id"] = serde_json::json!("ssh://other/work/.git");
    let hostile: proofread_git::RepositorySummary =
        serde_json::from_value(json).expect("it decodes");
    let opened = RepositoryOpen::Ready(hostile).on_host("dev");
    assert!(
        matches!(opened, RepositoryOpen::Unusable { .. }),
        "refused: {opened:?}"
    );
}
