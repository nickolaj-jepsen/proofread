//! The read-only navigation catalog: existing worktrees and refs.
//!
//! Expected values are written from the fixture's own arrangement: which commit
//! a ref names, which branch each checkout has, and which directory disappeared.

mod support;

use proofread_git::{RefKind, read_history_at, read_navigation};
use support::{Change, Fixture};

/// A repository with three commits on `main`.
fn linear() -> Fixture {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[Change::Text("notes.txt", "alpha\n")],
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

/// Add a linked worktree on its own branch at `HEAD`, returning its directory.
fn linked_worktree(fixture: &Fixture, name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let checkout = tempfile::TempDir::new().expect("a temporary checkout directory");
    let linked = checkout.path().join(name);
    fixture
        .repository()
        .branch(
            name,
            &fixture
                .repository()
                .head()
                .unwrap()
                .peel_to_commit()
                .unwrap(),
            false,
        )
        .expect("a branch for the linked worktree");
    let reference = fixture
        .repository()
        .find_reference(&format!("refs/heads/{name}"))
        .expect("the linked branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    fixture
        .repository()
        .worktree(name, &linked, Some(&options))
        .expect("create a linked worktree");
    (checkout, linked)
}

#[test]
fn the_catalog_lists_the_main_and_every_existing_linked_worktree() {
    let fixture = linear();
    let (_checkout, linked) = linked_worktree(&fixture, "review");

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let worktrees = catalog.worktrees();
    assert_eq!(worktrees.len(), 2, "the main checkout and the linked one");
    let main = &worktrees[0];
    assert!(
        main.is_main(),
        "the shared checkout is named as the main one"
    );
    assert_eq!(main.path(), fixture.path());
    assert_eq!(
        main.head(),
        Some(&proofread_git::HeadState::Branch {
            name: "main".to_owned()
        })
    );
    assert_eq!(main.problem(), None);
    let review = &worktrees[1];
    assert!(!review.is_main());
    assert_eq!(review.path(), linked.as_path());
    assert_eq!(review.name(), "review");
    assert_eq!(
        review.head(),
        Some(&proofread_git::HeadState::Branch {
            name: "review".to_owned()
        }),
        "each checkout has its own checked-out branch"
    );
    assert_eq!(review.problem(), None);
}

#[test]
fn the_catalog_lists_local_branches_and_locally_cached_remote_refs() {
    let fixture = linear();
    let root = fixture
        .repository()
        .revparse_single("HEAD~2")
        .expect("the root commit")
        .id();
    fixture
        .repository()
        .reference(
            "refs/remotes/origin/topic",
            root,
            false,
            "a cached remote ref",
        )
        .expect("a cached remote-tracking ref");

    let head = fixture.head_oid().expect("a head commit").to_string();
    let root = root.to_string();
    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let refs = catalog.refs();
    let local: Vec<(&str, &str)> = refs
        .iter()
        .filter(|entry| entry.kind() == RefKind::LocalBranch)
        .map(|entry| (entry.name(), entry.oid()))
        .collect();
    assert_eq!(
        local,
        vec![("refs/heads/main", head.as_str())],
        "the fixture's one local branch is listed with its tip"
    );
    let remote: Vec<(&str, &str)> = refs
        .iter()
        .filter(|entry| entry.kind() == RefKind::RemoteTracking)
        .map(|entry| (entry.name(), entry.oid()))
        .collect();
    assert_eq!(
        remote,
        vec![("refs/remotes/origin/topic", root.as_str())],
        "a cached remote-tracking ref is listed by its full name"
    );
    assert_eq!(
        refs.iter()
            .find(|entry| entry.kind() == RefKind::RemoteTracking)
            .map(|entry| entry.display()),
        Some("origin/topic".to_owned()),
        "the display form drops the refs/remotes/ prefix"
    );
    assert!(
        !local_branch_exists(fixture.path(), "topic"),
        "listing a cached remote ref creates no local branch"
    );
}

/// Whether a local branch with this name exists on disk.
fn local_branch_exists(path: &std::path::Path, name: &str) -> bool {
    let repository = git2::Repository::open(path).expect("the fixture repository");
    repository
        .find_reference(&format!("refs/heads/{name}"))
        .is_ok()
}

#[test]
fn inspecting_a_ref_reads_only_that_ref_and_changes_nothing() {
    let fixture = linear();
    let root = fixture
        .repository()
        .revparse_single("HEAD~2")
        .expect("the root commit")
        .id();
    fixture
        .repository()
        .reference(
            "refs/remotes/origin/topic",
            root,
            false,
            "a cached remote ref",
        )
        .expect("a cached remote-tracking ref");
    let refs_before = fixture.refs();
    let head_before = fixture.head_oid();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let page = read_history_at(
        fixture.path(),
        Some("refs/remotes/origin/topic"),
        None,
        proofread_git::HISTORY_PAGE_SIZE,
    )
    .expect("the inspected ref's own history");
    assert_eq!(
        page.entries()
            .iter()
            .map(|entry| entry.subject())
            .collect::<Vec<_>>(),
        vec!["Open the workspace"],
        "only commits reachable from the inspected ref are read"
    );

    let problem = read_history_at(fixture.path(), Some("refs/heads/absent"), None, 10)
        .expect_err("a ref that is not on disk is an error, not an empty page");
    assert!(
        problem.message().contains("refs/heads/absent"),
        "the failure names the ref: {}",
        problem.message()
    );

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(fixture.head_oid(), head_before, "HEAD is unchanged");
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
        catalog.refs().len(),
        refs_before.len(),
        "the catalog reports exactly the refs on disk"
    );
}

#[test]
fn a_missing_linked_worktree_is_reported_and_the_others_stay_usable() {
    let fixture = linear();
    let (_checkout, linked) = linked_worktree(&fixture, "review");
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let worktrees = catalog.worktrees();
    let review = worktrees
        .iter()
        .find(|entry| entry.name() == "review")
        .expect("the removed checkout is still listed by its name");
    assert_eq!(review.path(), linked.as_path());
    assert!(
        review.problem().is_some(),
        "a checkout that disappeared is reported instead of dropped"
    );
    assert_eq!(review.head(), None);
    let main = worktrees
        .iter()
        .find(|entry| entry.is_main())
        .expect("the main checkout");
    assert_eq!(main.problem(), None);
    assert!(
        main.head().is_some(),
        "the usable checkout keeps its branch"
    );
}

#[test]
fn a_detached_checkout_is_reported_as_detached_in_the_catalog() {
    let fixture = linear();
    let root = fixture
        .repository()
        .revparse_single("HEAD~2")
        .expect("the root commit")
        .id();
    fixture
        .repository()
        .set_head_detached(root)
        .expect("detach the fixture HEAD");

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let main = &catalog.worktrees()[0];
    assert!(
        matches!(main.head(), Some(proofread_git::HeadState::Detached { .. })),
        "the main checkout is detached: {:?}",
        main.head()
    );
}
