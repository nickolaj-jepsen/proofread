//! The aggregate branch comparison against temporary real repositories.
//!
//! Every expected path and revision is a literal written from the fixture's own
//! history, not recomputed the way the adapter reads it.

mod support;

use proofread_comparison::{BranchComparisonMode, FileStatus};
use proofread_git::{BranchRequest, pin_revision, read_branch_comparison};
use support::Fixture;

/// A history that diverged from a common root.
///
/// ```text
/// root --- main-tip          (adds target-only.txt, edits shared.txt on main)
///      \-- topic-tip         (adds feature.txt, edits shared.txt on topic)
/// ```
struct Diverged {
    fixture: Fixture,
    root: git2::Oid,
    main_tip: git2::Oid,
    topic_tip: git2::Oid,
}

fn diverged() -> Diverged {
    let fixture = Fixture::empty();
    let root_tree = fixture.tree(&[("shared.txt", "one\ntwo\n"), ("base.txt", "base\n")]);
    let root = fixture.commit_tree(
        "Open the workspace",
        root_tree,
        &[],
        Some("refs/heads/main"),
    );
    let main_tree = fixture.tree(&[
        ("shared.txt", "one\ntwo\n"),
        ("base.txt", "base\n"),
        ("target-only.txt", "landed on main\n"),
    ]);
    let main_tip = fixture.commit_tree(
        "Land unrelated work",
        main_tree,
        &[root],
        Some("refs/heads/main"),
    );
    let topic_tree = fixture.tree(&[
        ("shared.txt", "one\nTWO\n"),
        ("base.txt", "base\n"),
        ("feature.txt", "the proposal\n"),
    ]);
    let topic_tip = fixture.commit_tree(
        "Propose the feature",
        topic_tree,
        &[root],
        Some("refs/heads/topic"),
    );
    Diverged {
        fixture,
        root,
        main_tip,
        topic_tip,
    }
}

fn paths(comparison: &proofread_comparison::Comparison) -> Vec<(String, FileStatus)> {
    comparison
        .files()
        .iter()
        .map(|file| (file.path().to_owned(), file.status()))
        .collect()
}

#[test]
fn merge_base_mode_shows_only_what_the_feature_proposes() {
    let history = diverged();
    let base = pin_revision(history.fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(history.fixture.path(), "topic").expect("the feature resolves");

    let review = read_branch_comparison(
        history.fixture.path(),
        &BranchRequest::new(base, head, BranchComparisonMode::MergeBase),
    )
    .expect("the branches compare");

    assert_eq!(
        paths(review.comparison()),
        vec![
            ("feature.txt".to_owned(), FileStatus::Added),
            ("shared.txt".to_owned(), FileStatus::Modified),
        ],
        "the target's own work is not presented as a proposed edit"
    );
    assert_eq!(review.mode(), BranchComparisonMode::MergeBase);
    assert_eq!(review.base().name(), "main");
    assert_eq!(review.base().id(), history.main_tip.to_string());
    assert_eq!(review.head().name(), "topic");
    assert_eq!(review.head().id(), history.topic_tip.to_string());
    assert_eq!(
        review.merge_base(),
        Some(history.root.to_string().as_str()),
        "the resolved merge base is exposed"
    );
    assert_eq!(
        review.effective_base(),
        history.root.to_string(),
        "the comparison starts at the merge base"
    );
}

#[test]
fn tip_to_tip_mode_also_shows_what_the_target_gained_since() {
    let history = diverged();
    let base = pin_revision(history.fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(history.fixture.path(), "topic").expect("the feature resolves");

    let review = read_branch_comparison(
        history.fixture.path(),
        &BranchRequest::new(base, head, BranchComparisonMode::TipToTip),
    )
    .expect("the branches compare");

    assert_eq!(
        paths(review.comparison()),
        vec![
            ("feature.txt".to_owned(), FileStatus::Added),
            ("shared.txt".to_owned(), FileStatus::Modified),
            ("target-only.txt".to_owned(), FileStatus::Deleted),
        ],
        "tip to tip is the literal difference between the two trees"
    );
    assert_eq!(review.mode(), BranchComparisonMode::TipToTip);
    assert_eq!(
        review.effective_base(),
        history.main_tip.to_string(),
        "the comparison starts at the target's tip"
    );
    assert_eq!(
        review.merge_base(),
        Some(history.root.to_string().as_str()),
        "the merge base is still reported for context"
    );
}

#[test]
fn the_two_modes_are_distinct_comparisons_of_the_same_pinned_revisions() {
    let history = diverged();
    let base = pin_revision(history.fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(history.fixture.path(), "topic").expect("the feature resolves");
    let read = |mode| {
        read_branch_comparison(
            history.fixture.path(),
            &BranchRequest::new(base.clone(), head.clone(), mode),
        )
        .expect("the branches compare")
    };

    let merge_base = read(BranchComparisonMode::MergeBase);
    let tip_to_tip = read(BranchComparisonMode::TipToTip);
    let again = read(BranchComparisonMode::MergeBase);

    assert_ne!(merge_base.comparison().id(), tip_to_tip.comparison().id());
    assert_eq!(
        merge_base.comparison().id(),
        again.comparison().id(),
        "the identity follows the pinned revisions and mode, not the read"
    );
}

#[test]
fn a_pinned_revision_keeps_meaning_after_its_branch_moves() {
    let history = diverged();
    let base = pin_revision(history.fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(history.fixture.path(), "topic").expect("the feature resolves");
    let moved_tree = history.fixture.tree(&[
        ("shared.txt", "one\ntwo\n"),
        ("later.txt", "pushed later\n"),
    ]);
    history.fixture.commit_tree(
        "Push while reading",
        moved_tree,
        &[history.topic_tip],
        Some("refs/heads/topic"),
    );

    let review = read_branch_comparison(
        history.fixture.path(),
        &BranchRequest::new(base, head, BranchComparisonMode::MergeBase),
    )
    .expect("the pinned revisions still compare");

    assert_eq!(
        paths(review.comparison()),
        vec![
            ("feature.txt".to_owned(), FileStatus::Added),
            ("shared.txt".to_owned(), FileStatus::Modified),
        ],
        "a push after pinning does not move the text in front of the reviewer"
    );
}

#[test]
fn histories_with_no_common_ancestor_say_so_and_still_compare_tip_to_tip() {
    let fixture = Fixture::empty();
    let first = fixture.tree(&[("a.txt", "a\n")]);
    fixture.commit_tree("First root", first, &[], Some("refs/heads/main"));
    let second = fixture.tree(&[("b.txt", "b\n")]);
    fixture.commit_tree("Second root", second, &[], Some("refs/heads/orphan"));
    let base = pin_revision(fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(fixture.path(), "orphan").expect("the feature resolves");

    let problem = read_branch_comparison(
        fixture.path(),
        &BranchRequest::new(base.clone(), head.clone(), BranchComparisonMode::MergeBase),
    )
    .expect_err("there is no merge base to start from");
    assert!(
        problem.message().contains("no common ancestor"),
        "the reason is stated: {}",
        problem.message()
    );

    let review = read_branch_comparison(
        fixture.path(),
        &BranchRequest::new(base, head, BranchComparisonMode::TipToTip),
    )
    .expect("tip to tip needs no ancestor");
    assert_eq!(review.merge_base(), None);
    assert_eq!(review.comparison().files().len(), 2);
}

#[test]
fn a_revision_that_is_not_a_commit_is_refused() {
    let history = diverged();
    let problem = pin_revision(history.fixture.path(), "no-such-branch")
        .expect_err("an unknown branch cannot be pinned");
    assert!(
        problem.message().contains("no-such-branch"),
        "{}",
        problem.message()
    );
}

#[test]
fn reading_a_branch_comparison_changes_no_checkout_ref_index_or_working_file() {
    let history = diverged();
    let fixture = &history.fixture;
    let head_before = fixture.head_oid();
    let refs_before = fixture.refs();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();
    let empty_tree_before = fixture.has_empty_tree_object();

    for mode in [
        BranchComparisonMode::MergeBase,
        BranchComparisonMode::TipToTip,
    ] {
        let base = pin_revision(fixture.path(), "main").expect("the target resolves");
        let head = pin_revision(fixture.path(), "topic").expect("the feature resolves");
        read_branch_comparison(fixture.path(), &BranchRequest::new(base, head, mode))
            .expect("the branches compare");
    }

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
        "no object was written"
    );
}

#[test]
fn the_features_own_commits_are_named_and_the_targets_are_not() {
    let history = diverged();
    let second = history.fixture.tree(&[
        ("shared.txt", "one\nTWO\n"),
        ("base.txt", "base\n"),
        ("feature.txt", "the proposal\nand more\n"),
    ]);
    let second_tip = history.fixture.commit_tree(
        "Extend the proposal",
        second,
        &[history.topic_tip],
        Some("refs/heads/topic"),
    );
    let base = pin_revision(history.fixture.path(), "main").expect("the target resolves");
    let head = pin_revision(history.fixture.path(), "topic").expect("the feature resolves");

    for mode in [
        BranchComparisonMode::MergeBase,
        BranchComparisonMode::TipToTip,
    ] {
        let review = read_branch_comparison(
            history.fixture.path(),
            &BranchRequest::new(base.clone(), head.clone(), mode),
        )
        .expect("the comparison reads");

        let commits: Vec<(&str, &str, &str)> = review
            .commits()
            .iter()
            .map(|commit| (commit.id(), commit.subject(), commit.author()))
            .collect();
        assert_eq!(
            commits,
            [
                (
                    second_tip.to_string().as_str(),
                    "Extend the proposal",
                    "Ada Lovelace"
                ),
                (
                    history.topic_tip.to_string().as_str(),
                    "Propose the feature",
                    "Ada Lovelace"
                ),
            ],
            "{mode:?}: newest first, only what the feature added since the target"
        );
        assert!(!review.commits_truncated());
    }
}

#[test]
fn a_moved_or_deleted_branch_is_noticed_without_touching_anything() {
    use proofread_git::{TipMove, check_branch_tips};

    let history = diverged();
    let path = history.fixture.path();
    let base = pin_revision(path, "main").unwrap();
    let head = pin_revision(path, "topic").unwrap();
    let before = (
        history.fixture.refs(),
        history.fixture.index_bytes(),
        history.fixture.worktree_bytes(),
    );

    let unchanged = check_branch_tips(path, &base, &head).unwrap();
    assert_eq!(unchanged.base(), &TipMove::Same);
    assert_eq!(unchanged.head(), &TipMove::Same);

    // Two commits on the feature: the old tip is an ancestor of the new one.
    let one = history.fixture.commit_tree(
        "One more",
        history
            .fixture
            .tree(&[("shared.txt", "one\nTWO\n"), ("feature.txt", "v2\n")]),
        &[history.topic_tip],
        Some("refs/heads/topic"),
    );
    let two = history.fixture.commit_tree(
        "And another",
        history
            .fixture
            .tree(&[("shared.txt", "one\nTWO\n"), ("feature.txt", "v3\n")]),
        &[one],
        Some("refs/heads/topic"),
    );
    let moved = check_branch_tips(path, &base, &head).unwrap();
    assert_eq!(moved.base(), &TipMove::Same);
    assert_eq!(
        moved.head(),
        &TipMove::Moved {
            to: two.to_string(),
            new_commits: Some(2)
        }
    );

    // History rewritten: the old tip is not an ancestor of the new one.
    let rewritten = history.fixture.commit_tree(
        "Amended",
        history
            .fixture
            .tree(&[("shared.txt", "one\nTWO\n"), ("feature.txt", "amended\n")]),
        &[history.root],
        None,
    );
    history
        .fixture
        .repository()
        .reference("refs/heads/topic", rewritten, true, "force-move")
        .unwrap();
    let amended = check_branch_tips(path, &base, &head).unwrap();
    assert_eq!(
        amended.head(),
        &TipMove::Moved {
            to: rewritten.to_string(),
            new_commits: None
        }
    );

    // The target moved on its own.
    let landed = history.fixture.commit_tree(
        "More on main",
        history
            .fixture
            .tree(&[("shared.txt", "one\ntwo\n"), ("more.txt", "x\n")]),
        &[history.main_tip],
        Some("refs/heads/main"),
    );
    let target = check_branch_tips(path, &base, &head).unwrap();
    assert_eq!(
        target.base(),
        &TipMove::Moved {
            to: landed.to_string(),
            new_commits: Some(1)
        }
    );

    // A deleted branch is said to be gone, not an error.
    history
        .fixture
        .repository()
        .find_reference("refs/heads/topic")
        .unwrap()
        .delete()
        .unwrap();
    let gone = check_branch_tips(path, &base, &head).unwrap();
    assert_eq!(gone.head(), &TipMove::Gone);
    assert!(gone.moved());

    // Only refs the test itself moved differ: the check wrote nothing.
    let after_refs = history.fixture.refs();
    assert!(
        after_refs
            .iter()
            .all(|(name, _)| name != "refs/heads/topic")
    );
    assert_eq!(history.fixture.index_bytes(), before.1);
    assert_eq!(history.fixture.worktree_bytes(), before.2);
}

#[test]
fn what_a_branch_gained_since_a_head_counts_new_commits_and_notices_a_rewrite() {
    use proofread_git::read_new_since;

    let history = diverged();
    let path = history.fixture.path();
    let was = history.topic_tip.to_string();
    let found = read_new_since(path, &was, &was).unwrap();
    assert_eq!(
        (found.count(), found.rewritten()),
        (0, false),
        "nothing new"
    );

    let one = history.fixture.commit_tree(
        "One more",
        history.fixture.tree(&[("feature.txt", "v2\n")]),
        &[history.topic_tip],
        None,
    );
    let two = history.fixture.commit_tree(
        "And another",
        history.fixture.tree(&[("feature.txt", "v3\n")]),
        &[one],
        None,
    );
    let found = read_new_since(path, &was, &two.to_string()).unwrap();
    assert_eq!((found.count(), found.rewritten()), (2, false));

    // A tip that does not hold the old head was rewritten, and says how much
    // of it is not in the old head.
    let amended = history.fixture.commit_tree(
        "Amended",
        history.fixture.tree(&[("feature.txt", "amended\n")]),
        &[history.root],
        None,
    );
    let found = read_new_since(path, &was, &amended.to_string()).unwrap();
    assert_eq!((found.count(), found.rewritten()), (1, true));
}

#[test]
fn commits_between_two_revisions_are_counted_and_a_commit_holding_says_what_each_review_covers() {
    use proofread_git::{commits_between, read_commit_holding, read_ref_tips};

    let history = diverged();
    let path = history.fixture.path();
    let one = history.fixture.commit_tree(
        "One more",
        history.fixture.tree(&[("feature.txt", "v2\n")]),
        &[history.topic_tip],
        Some("refs/heads/topic"),
    );
    let two = history.fixture.commit_tree(
        "And another",
        history.fixture.tree(&[("feature.txt", "v3\n")]),
        &[one],
        Some("refs/heads/topic"),
    );
    let (root, tip) = (history.root.to_string(), two.to_string());
    assert_eq!(commits_between(path, &root, &tip).unwrap(), 3);
    assert_eq!(commits_between(path, &tip, &tip).unwrap(), 0);
    assert_eq!(commits_between(path, &tip, &root).unwrap(), 0, "not ahead");
    assert!(commits_between(path, "not an id", &tip).is_err());

    let tips = read_ref_tips(history.fixture.repository()).unwrap();
    let find = |name: &str| tips.iter().find(|tip| tip.name() == name).unwrap().clone();
    let (topic, main) = (find("refs/heads/topic"), find("refs/heads/main"));
    // From the first commit of the topic branch: itself, then the two on top.
    let holding = read_commit_holding(
        path,
        &history.topic_tip.to_string(),
        std::slice::from_ref(&topic),
        Some(&main),
    )
    .unwrap();
    let held = &holding.holders()[0];
    assert_eq!(
        (held.to_tip(), held.up_to_here(), held.whole()),
        (Some(3), Some(1), Some(3))
    );
}
