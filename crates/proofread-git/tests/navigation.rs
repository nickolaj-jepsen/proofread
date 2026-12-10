//! The read-only navigation catalog: existing worktrees and refs.
//!
//! Expected values are written from the fixture's own arrangement: which commit
//! a ref names, which branch each checkout has, and which directory disappeared.

mod support;

use proofread_git::{HiddenRefs, HistoryScope, RefKind, read_history_at, read_navigation};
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

    fixture
        .repository()
        .reference("refs/tags/v1.0", root, false, "a tag")
        .expect("a tag");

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
        refs.iter().all(|entry| entry.kind() != RefKind::Tag),
        "a tag labels history; it is not a branch to choose: {refs:?}"
    );
    assert_eq!(
        catalog
            .tags()
            .iter()
            .map(|tag| (tag.name(), tag.oid()))
            .collect::<Vec<_>>(),
        vec![("refs/tags/v1.0", root.as_str())],
        "tags are listed on their own, by full name"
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
        HistoryScope::Ref("refs/remotes/origin/topic"),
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

    let problem = read_history_at(
        fixture.path(),
        HistoryScope::Ref("refs/heads/absent"),
        None,
        10,
    )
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

/// A repository whose Git directory lives outside its working tree.
///
/// This is the layout `git init --separate-git-dir` produces: the working tree
/// holds a `.git` file pointing at a Git directory somewhere else, and that Git
/// directory's parent can be an unrelated repository. It has no `core.worktree`
/// (git does not write one), so the main checkout cannot be recovered from it.
struct SeparateGitDir {
    _root: tempfile::TempDir,
    main: std::path::PathBuf,
    linked: std::path::PathBuf,
    other: std::path::PathBuf,
    gitdir: std::path::PathBuf,
}

fn separate_git_dir_fixture() -> SeparateGitDir {
    let root = tempfile::TempDir::new().expect("a temporary root");
    let other = root.path().join("other");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("unrelated");
    let unrelated = git2::Repository::init_opts(&other, &options).expect("an unrelated repo");
    {
        std::fs::write(other.join("unrelated.txt"), "another repository\n")
            .expect("an unrelated file");
        let signature = unrelated
            .signature()
            .or_else(|_| {
                git2::Signature::new(
                    "Ada Lovelace",
                    "ada@example.com",
                    &git2::Time::new(1_709_543_520, 60),
                )
            })
            .expect("a signature");
        let mut index = unrelated.index().expect("an index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        let tree_id = index.write_tree().expect("a tree");
        index.write().expect("write the index");
        let tree = unrelated.find_tree(tree_id).expect("tree");
        unrelated
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Unrelated repository",
                &tree,
                &[],
            )
            .expect("an unrelated commit");
    }

    let gitdir = other.join("separate-a.gitdir");
    let mut options = git2::RepositoryInitOptions::new();
    options.bare(true).initial_head("main");
    let repo = git2::Repository::init_opts(&gitdir, &options).expect("the separate git directory");
    repo.config()
        .expect("config")
        .set_bool("core.bare", false)
        .expect("core.bare=false");

    let main = root.path().join("main-a");
    std::fs::create_dir_all(&main).expect("the main checkout");
    std::fs::write(main.join(".git"), format!("gitdir: {}\n", gitdir.display()))
        .expect("the main checkout's .git file");

    let main_repo = git2::Repository::open_ext(
        &main,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&std::ffi::OsStr>(),
    )
    .expect("open the main checkout");
    {
        std::fs::write(main.join("notes.txt"), "main checkout\n").expect("a main file");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let mut index = main_repo.index().expect("an index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        let tree_id = index.write_tree().expect("a tree");
        index.write().expect("write the index");
        let tree = main_repo.find_tree(tree_id).expect("tree");
        main_repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Main checkout",
                &tree,
                &[],
            )
            .expect("a main commit");
    }
    let head = main_repo.head().unwrap().peel_to_commit().unwrap();
    main_repo
        .branch("topic", &head, false)
        .expect("a topic branch");
    let reference = main_repo
        .find_reference("refs/heads/topic")
        .expect("the topic ref");
    let linked = root.path().join("linked-a");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    main_repo
        .worktree("linked-a", &linked, Some(&options))
        .expect("a linked worktree");

    SeparateGitDir {
        _root: root,
        main,
        linked,
        other,
        gitdir,
    }
}

#[test]
fn a_separate_git_dir_linked_worktree_never_names_an_unrelated_repository_as_main() {
    let fixture = separate_git_dir_fixture();
    // The two checkouts are one repository; the directory beside the shared Git
    // directory is a different repository that merely looks like a candidate.
    let main_open = proofread_git::open(&fixture.main);
    let linked_open = proofread_git::open(&fixture.linked);
    let unrelated_open = proofread_git::open(&fixture.other);
    assert_eq!(
        main_open.summary().map(|summary| summary.id()),
        linked_open.summary().map(|summary| summary.id()),
        "the main and linked checkouts share one repository identity"
    );
    assert_ne!(
        linked_open.summary().map(|summary| summary.id()),
        unrelated_open.summary().map(|summary| summary.id()),
        "the directory beside the shared Git directory is another repository"
    );

    // Read from the linked checkout: the main checkout is not recoverable from
    // this layout, and the unrelated repository must not be presented as it.
    let catalog = read_navigation(&fixture.linked).expect("a readable catalog");
    assert!(
        !catalog
            .worktrees()
            .iter()
            .any(|entry| entry.path() == fixture.other),
        "the unrelated repository is not listed as a checkout: {:?}",
        catalog
            .worktrees()
            .iter()
            .map(|entry| entry.path().to_path_buf())
            .collect::<Vec<_>>()
    );
    assert!(
        !catalog.worktrees().iter().any(|entry| entry.is_main()),
        "no checkout is claimed as the repository's main one"
    );
    assert!(
        catalog
            .worktrees()
            .iter()
            .any(|entry| entry.path() == fixture.linked
                && matches!(entry.head(), Some(proofread_git::HeadState::Branch { name }) if name == "topic")),
        "the selected linked checkout stays usable"
    );
    let problem = catalog.problem().unwrap_or_default();
    assert!(
        problem.contains("main checkout cannot be identified"),
        "the catalog explains why no main checkout is listed: {problem}"
    );

    // Read from the main checkout: it knows its own working tree, and still does
    // not adopt the neighbouring repository.
    let own = read_navigation(&fixture.main).expect("a readable catalog");
    assert!(own.worktrees().iter().any(|entry| entry.is_main()
        && entry.path() == fixture.main
        && matches!(entry.head(), Some(proofread_git::HeadState::Branch { name }) if name == "main")));
    assert!(
        own.worktrees()
            .iter()
            .any(|entry| entry.path() == fixture.linked)
    );
    assert!(
        !own.worktrees()
            .iter()
            .any(|entry| entry.path() == fixture.other)
    );

    // The Git directory itself is not a checkout either.
    assert!(
        !own.worktrees()
            .iter()
            .any(|entry| entry.path() == fixture.gitdir)
    );
}

#[test]
fn a_bare_repository_lists_no_invented_main_checkout() {
    let root = tempfile::TempDir::new().expect("a temporary root");
    let bare = root.path().join("bare.git");
    let mut options = git2::RepositoryInitOptions::new();
    options.bare(true).initial_head("main");
    git2::Repository::init_opts(&bare, &options).expect("a bare repository");

    let catalog = read_navigation(&bare).expect("a readable catalog");
    assert!(
        catalog.worktrees().is_empty(),
        "a bare repository has no checkout to list: {:?}",
        catalog
            .worktrees()
            .iter()
            .map(|entry| entry.path().to_path_buf())
            .collect::<Vec<_>>()
    );
    assert_eq!(catalog.problem(), None);
}

#[test]
fn a_linked_worktree_replaced_by_another_repository_is_reported_not_offered() {
    let fixture = linear();
    let (_checkout, linked) = linked_worktree(&fixture, "review");
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    // The path now holds an unrelated repository, while the main repository
    // still records a worktree there.
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("intruder");
    let intruder = git2::Repository::init_opts(&linked, &options).expect("a replacement repo");
    {
        std::fs::write(linked.join("intruder.txt"), "not proofread\n").expect("a file");
        let signature = git2::Signature::new(
            "Mallory",
            "mallory@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let mut index = intruder.index().expect("an index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        let tree_id = index.write_tree().expect("a tree");
        index.write().expect("write the index");
        let tree = intruder.find_tree(tree_id).expect("tree");
        intruder
            .commit(Some("HEAD"), &signature, &signature, "Intruder", &tree, &[])
            .expect("an intruder commit");
    }

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let review = catalog
        .worktrees()
        .iter()
        .find(|entry| entry.name() == "review")
        .expect("the replaced path is still recorded");
    assert_eq!(review.head(), None, "its unrelated head is not reported");
    let problem = review.problem().unwrap_or_default();
    assert!(
        problem.contains("different repository"),
        "the entry says the checkout belongs to another repository: {problem}"
    );
    let main = catalog
        .worktrees()
        .iter()
        .find(|entry| entry.is_main())
        .expect("the main checkout");
    assert_eq!(main.problem(), None);
    assert!(main.head().is_some());
}

#[test]
fn the_catalog_names_the_default_branch_from_the_remote_head_else_main_or_master() {
    let fixture = linear();
    let root = fixture
        .repository()
        .revparse_single("HEAD~2")
        .expect("the root commit")
        .id();
    let repository = fixture.repository();
    // A branch that sorts before `main` and is not the default.
    repository
        .reference("refs/heads/feature/a-first", root, false, "a feature")
        .expect("a feature branch");
    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    assert_eq!(
        catalog.default_branch(),
        Some("refs/heads/main"),
        "with no remote HEAD, `main` is the default, whatever sorts first"
    );

    // The remote says its default is `develop`: that wins over `main`.
    repository
        .reference("refs/heads/develop", root, false, "the default")
        .expect("develop");
    repository
        .reference("refs/remotes/origin/develop", root, false, "cached")
        .expect("a cached develop");
    repository
        .reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
            false,
            "the remote head",
        )
        .expect("the remote HEAD");
    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    assert_eq!(
        catalog.default_branch(),
        Some("refs/heads/develop"),
        "the remote HEAD's target is the default, as the local branch of that name"
    );
}

#[test]
fn a_repository_with_neither_a_remote_head_nor_main_has_no_default_branch() {
    let fixture = linear();
    fixture
        .repository()
        .find_branch("main", git2::BranchType::Local)
        .expect("main")
        .rename("trunk", false)
        .expect("rename main");
    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    assert_eq!(catalog.default_branch(), None);
}

#[test]
fn branch_activity_lists_the_other_local_branches_newest_first_with_how_far_ahead_each_is() {
    let fixture = linear();
    let repository = fixture.repository();
    let head = repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .expect("the tip of main");
    let root = repository
        .revparse_single("HEAD~2")
        .expect("the root commit")
        .id();
    repository
        .reference("refs/heads/old", root, false, "an old branch")
        .expect("an old branch");
    let later = git2::Signature::new(
        "Mira K",
        "mira@example.com",
        &git2::Time::new(head.time().seconds() + 600, 0),
    )
    .expect("a signature");
    let tree = head.tree().expect("the tree of main");
    repository
        .commit(
            Some("refs/heads/topic"),
            &later,
            &later,
            "Propose the feature",
            &tree,
            &[&head],
        )
        .expect("a commit past main");

    let catalog = read_navigation(fixture.path()).expect("a readable catalog");
    let listed: Vec<(&str, Option<usize>)> = catalog
        .branch_activity()
        .iter()
        .map(|entry| (entry.tip().name(), entry.ahead()))
        .collect();
    assert_eq!(
        listed,
        vec![("refs/heads/topic", Some(1)), ("refs/heads/old", Some(0))],
        "the default branch is not listed, and the newest change comes first"
    );
    assert_eq!(
        catalog.branch_activity()[0].committed_seconds(),
        head.time().seconds() + 600
    );
}

#[test]
fn hiding_a_branch_drops_only_the_commits_no_visible_tip_reaches() {
    let fixture = linear();
    let base = fixture.head_oid().expect("main's tip");
    fixture
        .repository()
        .branch(
            "topic",
            &fixture.repository().find_commit(base).unwrap(),
            false,
        )
        .expect("a second branch");
    fixture.commit_on(
        "refs/heads/topic",
        "Only on topic",
        &[Change::Text("topic.txt", "topic\n")],
    );
    fixture.commit_on(
        "refs/heads/main",
        "Only on main",
        &[Change::Text("main.txt", "main\n")],
    );
    let subjects = |hidden: &[&str]| -> Vec<String> {
        let hidden = HiddenRefs::from_parts(hidden.iter().map(|name| (*name).to_owned()), []);
        let mut subjects: Vec<String> = read_history_at(
            fixture.path(),
            HistoryScope::Visible { hidden: &hidden },
            None,
            proofread_git::HISTORY_PAGE_SIZE,
        )
        .expect("the visible history")
        .entries()
        .iter()
        .map(|entry| entry.subject().to_owned())
        .collect();
        subjects.sort();
        subjects
    };
    let shared = [
        "Explain the sample",
        "Open the workspace",
        "Split the workspace",
    ];
    let with = |own: &str| {
        let mut expected: Vec<String> =
            shared.iter().map(|subject| (*subject).to_owned()).collect();
        expected.push(own.to_owned());
        expected.sort();
        expected
    };

    assert_eq!(
        subjects(&["refs/heads/topic"]),
        with("Only on main"),
        "hiding topic drops its own commit and keeps the commits main shares with it"
    );
    assert_eq!(
        subjects(&["refs/heads/main"]),
        with("Only on topic"),
        "the shared commits stay when the other branch is hidden"
    );
    assert!(
        subjects(&["refs/heads/main", "refs/heads/topic"]).is_empty(),
        "with every tip hidden there is nothing to walk"
    );
}

/// A prefix hides every ref under it however many there are, and the saved
/// form (names plus prefixes) round-trips without losing any of them.
#[test]
fn a_hidden_prefix_hides_more_refs_than_a_saved_list_could_name() {
    let fixture = linear();
    let base = fixture.head_oid().expect("main's tip");
    let commit = fixture.repository().find_commit(base).unwrap();
    let later = fixture.commit_on(
        "refs/heads/main",
        "Only the remotes",
        &[Change::Text("remote.txt", "remote\n")],
    );
    let own = fixture.repository().find_commit(later).unwrap();
    fixture
        .repository()
        .reference("refs/heads/main", commit.id(), true, "back")
        .expect("main back at the base");
    for index in 0..300 {
        fixture
            .repository()
            .reference(
                &format!("refs/remotes/origin/b{index}"),
                own.id(),
                true,
                "a remote branch",
            )
            .expect("a remote branch");
    }
    let subjects = |hidden: &HiddenRefs| -> Vec<String> {
        read_history_at(
            fixture.path(),
            HistoryScope::Visible { hidden },
            None,
            proofread_git::HISTORY_PAGE_SIZE,
        )
        .expect("the visible history")
        .entries()
        .iter()
        .map(|entry| entry.subject().to_owned())
        .collect()
    };
    assert!(subjects(&HiddenRefs::new()).contains(&"Only the remotes".to_owned()));

    let mut hidden = HiddenRefs::new();
    hidden.hide_prefix("refs/remotes/");
    let saved = HiddenRefs::from_parts(
        hidden.names().iter().cloned(),
        hidden.prefixes().iter().cloned(),
    );
    assert!(
        saved.names().is_empty(),
        "the group is one prefix, not 300 names"
    );
    assert!(!subjects(&saved).contains(&"Only the remotes".to_owned()));
}

#[test]
fn hidden_groups_hide_later_refs_and_showing_one_ref_keeps_the_rest_hidden() {
    let all = [
        "refs/remotes/origin/a",
        "refs/remotes/origin/b",
        "refs/remotes/up/c",
    ];
    let mut hidden = HiddenRefs::new();
    hidden.hide_name("refs/remotes/origin/a");
    hidden.hide_prefix("refs/remotes/");
    assert!(hidden.names().is_empty(), "the prefix absorbs the names");
    assert!(
        hidden.contains("refs/remotes/new/later"),
        "a later ref starts hidden"
    );
    assert!(!hidden.contains("refs/heads/main"));

    hidden.show_name("refs/remotes/origin/b", all);
    assert!(!hidden.contains("refs/remotes/origin/b"));
    assert!(hidden.contains("refs/remotes/origin/a") && hidden.contains("refs/remotes/up/c"));
    assert!(hidden.prefixes().is_empty());

    let mut hidden = HiddenRefs::new();
    hidden.hide_prefix("refs/remotes/");
    hidden.show_prefix("refs/remotes/origin/", all);
    assert!(!hidden.contains("refs/remotes/origin/a"));
    assert!(hidden.contains("refs/remotes/up/c"));
    hidden.show_prefix("refs/remotes/", all);
    assert!(hidden.is_empty());

    let mut hidden = HiddenRefs::from_parts(
        [
            "refs/remotes/origin/gone".to_owned(),
            "refs/remotes/origin/a".to_owned(),
        ],
        [
            "refs/remotes/dead/".to_owned(),
            "refs/remotes/origin/x/".to_owned(),
            "refs/heads/".to_owned(),
        ],
    );
    assert!(hidden.retain_existing(["refs/remotes/origin/a", "refs/remotes/origin/x/y"]));
    assert!(hidden.contains("refs/remotes/origin/a"));
    assert!(!hidden.contains("refs/remotes/origin/gone"));
    assert!(!hidden.prefixes().contains("refs/remotes/dead/"));
    assert!(hidden.prefixes().contains("refs/heads/"));
    assert!(hidden.prefixes().contains("refs/remotes/origin/x/"));
}
