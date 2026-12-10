use std::path::Path;

use proofread_git::{CheckoutOutcome, CheckoutRequest, RepositoryId, RepositorySummary};

use super::*;

/// The session the window's capability holds, over the adapter's own types.
type NativeSession = RepositorySession<RepositoryId, RepositorySummary>;

/// The native key of the checkout a summary describes, exactly as the window
/// builds it.
fn key(summary: &RepositorySummary) -> CheckoutKey<RepositoryId> {
    CheckoutKey::new(summary.id().clone(), summary.workdir(), summary.path())
}

/// The checkout a summary describes, as the window passes it for "on screen".
fn shown(summary: &RepositorySummary) -> Option<(&RepositoryId, &Path)> {
    Some((summary.id(), summary.path()))
}

/// A branch the reviewer can check out here.
fn local(display: &str) -> CheckoutChoice {
    CheckoutChoice {
        display: display.to_owned(),
        local_branch: true,
        checked_out_here: false,
    }
}

/// The summary a real checkout produced, opened through the production
/// adapter, before and after an actual write.
fn real_summaries() -> (tempfile::TempDir, RepositorySummary, RepositorySummary) {
    let dir = tempfile::TempDir::new().expect("a temporary repository");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let empty = repository
        .treebuilder(None)
        .expect("a tree builder")
        .write()
        .expect("an empty tree");
    let tree = repository.find_tree(empty).expect("a tree");
    let first = repository
        .commit(Some("HEAD"), &signature, &signature, "Root", &tree, &[])
        .expect("a commit");
    let second = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Next",
            &tree,
            &[&repository.find_commit(first).expect("the commit")],
        )
        .expect("a commit");
    repository
        .branch("review", &repository.find_commit(first).unwrap(), false)
        .expect("a review branch");
    let before = proofread_git::open(dir.path())
        .summary()
        .expect("the opened repository")
        .clone();
    let request = CheckoutRequest::new(
        before.path().to_path_buf(),
        before.id().clone(),
        before.head().clone(),
        before.head_oid().map(str::to_owned),
        "refs/heads/review",
        first.to_string(),
    );
    let outcome = proofread_git::checkout_branch(request);
    assert!(
        matches!(outcome, CheckoutOutcome::CheckedOut { .. }),
        "the fixture checks out: {outcome:?}"
    );
    let after = proofread_git::open(dir.path())
        .summary()
        .expect("the reopened repository")
        .clone();
    assert_ne!(
        before.head_oid(),
        after.head_oid(),
        "the branches differ: {second}"
    );
    (dir, before, after)
}

/// The summary an adoption produced, when it produced one.
fn adopted(
    adopt: Option<FreshReadback<RepositoryId, RepositorySummary>>,
) -> Option<RepositorySummary> {
    match adopt {
        Some(FreshReadback::Summary { summary, .. }) => Some(summary),
        _ => None,
    }
}

/// Supplemental regression: the *production* decision about superseding
/// reads, which a newer navigation must survive.
///
/// It pins the policy the UI test cannot force: the UI proves the end state
/// in the ordering the harness produces, while this pins the branch that
/// ordering hides. Removing the newer-intent guard (the old unconditional
/// supersede) makes this fail.
#[test]
fn a_write_supersedes_reads_only_when_nothing_newer_was_asked_for() {
    assert!(
        write_may_supersede(7, 7),
        "a write may supersede reads when the reviewer asked for nothing newer"
    );
    assert!(
        !write_may_supersede(7, 8),
        "a write must not supersede a request the reviewer made after it"
    );
    assert!(
        !write_may_supersede(7, 7 + 5),
        "several newer requests still mean the newest one wins"
    );
}

/// Supplemental regression: a read that started before the write adopts the
/// summary the write read back, from real Git state on both sides.
///
/// Ignoring the recorded version — the pre-write-summary rollback — makes
/// this fail.
#[test]
fn a_read_that_started_before_the_write_adopts_what_the_write_read_back() {
    let (_dir, before, after) = real_summaries();
    assert!(
        !key(&before).repository().as_str().is_empty(),
        "the fixture has a repository identity"
    );
    assert_eq!(
        key(&before),
        key(&after),
        "both summaries describe the same checkout"
    );
    let fresh = FreshReadback::Summary {
        version: 3,
        checkout: key(&after),
        summary: after.clone(),
    };
    // The read captured `before` at version 2, before the write published
    // version 3.
    let (adopt, clear) = adopt_fresh(2, Some(&fresh), &key(&before));
    assert_eq!(
        adopted(adopt.clone()).as_ref().map(RepositorySummary::head),
        Some(after.head()),
        "the read shows the branch the write actually landed on"
    );
    assert!(!clear, "a read that adopts the record does not spend it");
    assert_ne!(
        adopted(adopt).as_ref().map(RepositorySummary::head),
        Some(before.head()),
        "the pre-write branch is never restored by an overlapping read"
    );
}

/// Supplemental regression: a read that started at or after the record owns
/// its own summary and spends the record.
#[test]
fn a_read_that_started_at_or_after_the_write_speaks_for_itself() {
    let (_dir, _before, after) = real_summaries();
    let fresh = FreshReadback::Summary {
        version: 3,
        checkout: key(&after),
        summary: after.clone(),
    };
    let (adopt, clear) = adopt_fresh(3, Some(&fresh), &key(&after));
    assert!(adopt.is_none(), "an equally new read is not overridden");
    assert!(clear, "the record is spent once a read is at least as new");
    let (adopt, clear) = adopt_fresh(9, Some(&fresh), &key(&after));
    assert!(adopt.is_none(), "a newer read is not overridden");
    assert!(clear, "a newer read spends the record too");
}

/// Supplemental regression: the same physical checkout counts as one
/// identity however it was opened, and another worktree of the same
/// repository never adopts its truth.
#[test]
fn the_mutation_key_names_the_actual_checkout_not_the_typed_path() {
    let (checkout, before, _after) = real_summaries();
    let aliases = tempfile::TempDir::new().expect("a temporary alias directory");
    let alias_path = aliases.path().join("checkout-alias");
    std::os::unix::fs::symlink(checkout.path(), &alias_path).expect("a real checkout alias");
    let alias = proofread_git::open(&alias_path)
        .summary()
        .expect("the repository opened through its alias")
        .clone();
    assert_ne!(
        before.path(),
        alias.path(),
        "the accepted paths must differ as Paths, not merely as displayed text"
    );
    assert_eq!(
        key(&before),
        key(&alias),
        "one physical checkout has one mutation key through a real symlink"
    );

    // A different worktree of the same repository is a different identity,
    // so one checkout's write can never be applied to the other.
    let dir = tempfile::TempDir::new().expect("a temporary repository");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let empty = repository
        .treebuilder(None)
        .expect("a tree builder")
        .write()
        .expect("a tree");
    let tree = repository.find_tree(empty).expect("a tree");
    let root = repository
        .commit(Some("HEAD"), &signature, &signature, "Root", &tree, &[])
        .expect("a commit");
    let other = tempfile::TempDir::new().expect("a temporary checkout");
    let linked = other.path().join("linked");
    {
        // A worktree of the same repository needs a branch of its own; the
        // main checkout keeps `main`.
        {
            let commit = repository.find_commit(root).expect("the root commit");
            repository
                .branch("linked", &commit, false)
                .expect("a linked branch");
        }
        let reference = repository
            .find_reference("refs/heads/linked")
            .expect("the branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        repository
            .worktree("linked", &linked, Some(&options))
            .expect("a linked worktree");
    }
    let main_summary = proofread_git::open(dir.path())
        .summary()
        .expect("the main checkout")
        .clone();
    let linked_summary = proofread_git::open(&linked)
        .summary()
        .expect("the linked checkout")
        .clone();
    assert_eq!(
        main_summary.id(),
        linked_summary.id(),
        "both checkouts share one repository identity"
    );
    assert_ne!(
        key(&main_summary),
        key(&linked_summary),
        "the worktree distinguishes them"
    );
    let fresh = FreshReadback::Summary {
        version: 5,
        checkout: key(&main_summary),
        summary: main_summary.clone(),
    };
    let (adopt, clear) = adopt_fresh(1, Some(&fresh), &key(&linked_summary));
    assert!(
        adopt.is_none(),
        "one checkout's write truth is never adopted by another worktree"
    );
    assert!(!clear, "another worktree leaves the record alone");
    let _ = root;
}

/// Switching repository while a read is pending makes its answer stale: the
/// window drops it instead of applying it, and only the newer request's
/// answer is current.
#[test]
fn switching_repository_while_a_read_is_pending_drops_its_late_answer() {
    let mut session = NativeSession::new();
    let _ = session.begin_navigation();
    let first = session.begin_request();
    assert!(session.is_current(first), "the first open is current");

    // The reviewer opens another repository before the first answer lands.
    let settled = session.begin_navigation();
    assert!(!settled, "no command was waiting on the first open");
    let second = session.begin_request();
    assert!(
        !session.is_current(first),
        "the first open's late answer is stale and dropped"
    );
    assert!(session.is_current(second), "the newer open is current");
    assert_eq!(
        session.handoff_for(first),
        None,
        "a late answer releases no command it does not own"
    );
}

/// A write that finished is read back, recorded as the newest truth for its
/// checkout, and only then settled — once, by its own operation.
#[test]
fn a_finished_write_holds_commands_and_close_until_its_read_back_settles_it() {
    let (_dir, before, after) = real_summaries();
    let mut session = NativeSession::new();
    let started = session.summary_version();
    let operation = session.begin_checkout(
        "review".to_owned(),
        before.id().clone(),
        key(&before),
        before.path().to_path_buf(),
    );
    assert!(session.checkout_in_flight(), "the write is running");
    assert_eq!(
        session.checkout_branch(shown(&before)),
        Some("review"),
        "the checkout on screen names the branch being written"
    );
    assert_eq!(
        session.close_blocked_by_owned_operation(shown(&before)),
        Close::DeferredWithNotice,
        "a normal close waits for the write"
    );

    let written = match session.finish_write(None, None, shown(&before)) {
        WriteFinished::ReadBack(written) => written,
        other => panic!("a finished write is read back: {other:?}"),
    };
    assert!(!session.checkout_in_flight(), "the write itself is over");
    assert!(
        session.read_back_supersedes(&written),
        "nothing newer was asked for, so the read-back may supersede reads"
    );
    assert_eq!(
        session.checkout_refusal(Some(&local("other"))).as_deref(),
        Some(
            "`review` has been written and its actual state is still being read. Wait for \
             that to finish before choosing another branch."
        ),
        "a second command waits for the settlement"
    );
    assert_eq!(
        session.close_blocked_by_owned_operation(shown(&before)),
        Close::DeferredWithNotice,
        "a normal close waits for the read-back too"
    );
    assert_eq!(
        session.checkout_notice(shown(&before)),
        Some(
            "Finishing the checkout of `review`: its actual state is still being read. The \
             window stays open until it is known."
        )
    );

    let recorded = session.record_read_back(
        written.checkout(),
        Reopened::Readable {
            checkout: key(&after),
            path: after.path().to_path_buf(),
            summary: after.clone(),
        },
    );
    assert!(
        matches!(&recorded, FreshReadback::Summary { summary, .. } if summary == &after),
        "the read-back is recorded as the checkout's truth"
    );
    assert_eq!(
        adopted(session.adopt(started, &key(&before))).as_ref(),
        Some(&after),
        "a read that started before the write adopts what it read back"
    );
    assert!(
        session.settle(operation),
        "the command's own read-back releases it"
    );
    assert!(!session.settle(operation), "it is released once");
    assert_eq!(
        session.close_blocked_by_owned_operation(shown(&before)),
        Close::Allowed,
        "nothing is left to wait for"
    );
    assert_eq!(
        session.checkout_refusal(Some(&local("other"))),
        None,
        "the next command may start"
    );
}

/// A branch another checkout owns opens that checkout read-only; the command
/// settles when that open lands, and newer navigation may cancel only that.
#[test]
fn an_occupied_branch_settles_when_its_handoff_lands_or_is_abandoned() {
    let (_dir, before, _after) = real_summaries();
    let mut session = NativeSession::new();
    let operation = session.begin_checkout(
        "review".to_owned(),
        before.id().clone(),
        key(&before),
        before.path().to_path_buf(),
    );
    let owner = before.path().join("owner");
    let handoff = match session.finish_write(
        Some((owner.clone(), "owner".to_owned())),
        Some("That branch is already checked out in `owner`.".to_owned()),
        shown(&before),
    ) {
        WriteFinished::HandOff(handoff) => handoff,
        other => panic!("the owner is opened: {other:?}"),
    };
    assert_eq!(handoff.owner(), owner.as_path());
    assert_eq!(handoff.name(), "owner");
    // The capability opens the owner: a navigation, then a new request.
    assert!(!session.begin_navigation(), "nothing is a handoff yet");
    let generation = session.begin_request();
    assert_eq!(
        session.hand_off(handoff, true, generation),
        HandedOff::Opening
    );
    assert_eq!(session.handoff_for(generation), Some(operation));
    assert_eq!(
        session.checkout_notice(Some((before.id(), owner.as_path()))),
        Some("That branch is already checked out in `owner`."),
        "the explanation stands beside the checkout that was opened"
    );
    assert!(
        session.begin_navigation(),
        "newer navigation abandons the read-only handoff and releases the command"
    );
    assert_eq!(session.pending_operation(), None);
}

/// A checkout that cannot start says why, beside the checkout on screen only,
/// and starts nothing.
#[test]
fn a_refused_checkout_says_why_and_starts_nothing() {
    let (_dir, before, _after) = real_summaries();
    let mut session = NativeSession::new();
    assert_eq!(
        session.checkout_refusal(None).as_deref(),
        Some("Open a repository before checking out a branch."),
        "nothing is open"
    );
    let remote = CheckoutChoice {
        display: "origin/main".to_owned(),
        local_branch: false,
        checked_out_here: false,
    };
    let reason = session
        .checkout_refusal(Some(&remote))
        .expect("a remote-tracking ref is refused");
    assert_eq!(
        reason,
        "`origin/main` is a cached remote-tracking ref. Only existing local branches can be \
         checked out; opening one never creates a tracking branch."
    );
    let here = CheckoutChoice {
        display: "main".to_owned(),
        local_branch: true,
        checked_out_here: true,
    };
    assert_eq!(
        session.checkout_refusal(Some(&here)).as_deref(),
        Some("`main` is already the branch checked out here.")
    );
    session.record_refusal(&reason, shown(&before));
    assert!(!session.checkout_in_flight(), "a refusal starts no write");
    assert_eq!(session.pending_operation(), None, "nor a settlement");
    assert_eq!(
        session.checkout_notice(shown(&before)),
        Some(reason.as_str()),
        "the reason stands beside the checkout it was refused in"
    );
    let elsewhere = before.path().join("elsewhere");
    assert_eq!(
        session.checkout_notice(Some((before.id(), elsewhere.as_path()))),
        None,
        "another checkout never shows it"
    );

    session.begin_checkout(
        "review".to_owned(),
        before.id().clone(),
        key(&before),
        before.path().to_path_buf(),
    );
    assert_eq!(
        session.checkout_refusal(Some(&local("other"))).as_deref(),
        Some(
            "`review` is still being checked out. Wait for it to finish before choosing \
             another branch."
        ),
        "a second command is refused, not queued"
    );
    assert_eq!(session.checkout_notice(shown(&before)), None);
}

/// A read-back that finds the written path now belongs to another
/// repository is recorded as unknown, never paired with that summary.
#[test]
fn a_read_back_of_a_replaced_checkout_records_it_as_unknown() {
    let (_dir, before, _after) = real_summaries();
    let (_other_dir, other, _) = real_summaries();
    let mut session = NativeSession::new();
    let recorded = session.record_read_back(
        &key(&before),
        Reopened::Readable {
            checkout: key(&other),
            path: other.path().to_path_buf(),
            summary: other.clone(),
        },
    );
    match recorded {
        FreshReadback::Unavailable {
            version, checkout, ..
        } => {
            assert_eq!(version, 1, "stamped with the first write version");
            assert_eq!(checkout, key(&before), "keyed to the written checkout");
        }
        FreshReadback::Summary { .. } => panic!("another repository's summary is not adopted"),
    }
    assert_eq!(session.summary_version(), 1);
}

/// The picker's memory: most recent first, one entry per checkout, bounded,
/// and a seeded entry never displaces one this session visited.
#[test]
fn visited_repositories_are_remembered_most_recent_first_and_bounded() {
    let mut session = RepositorySession::<String, ()>::new();
    session.seed_repositories([KnownRepository::new("shared", "seeded", "/a")]);
    session.remember_repository(KnownRepository::new("shared", "fresh", "/b"));
    session.seed_repositories([KnownRepository::new("shared", "again", "/b")]);
    let names: Vec<_> = session.repositories().iter().map(|r| r.name()).collect();
    assert_eq!(names, ["fresh", "seeded"]);
    session.remember_repository(KnownRepository::new("shared", "seeded", "/a"));
    let names: Vec<_> = session.repositories().iter().map(|r| r.name()).collect();
    assert_eq!(names, ["seeded", "fresh"]);
    for index in 0..20 {
        session.remember_repository(KnownRepository::new("r", "n", format!("/{index}")));
    }
    assert_eq!(session.repositories().len(), MAX_KNOWN_REPOSITORIES);
}

/// One path on two machines is two checkouts: neither replaces the other.
#[test]
fn a_checkout_on_another_host_is_not_the_local_one_at_the_same_path() {
    let mut session = RepositorySession::<String, ()>::new();
    session.remember_repository(KnownRepository::new("/srv/app/.git", "app", "/srv/app"));
    session.remember_repository(
        KnownRepository::new("ssh://dev/srv/app/.git", "app", "/srv/app").on_host("dev"),
    );
    session.seed_repositories([KnownRepository::new("/srv/app/.git", "app", "/srv/app")]);
    let hosts: Vec<_> = session.repositories().iter().map(|r| r.host()).collect();
    assert_eq!(hosts, [Some("dev"), None]);
}
