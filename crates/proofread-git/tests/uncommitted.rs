mod support;

use proofread_comparison::{ChangedFile, FileStatus};
use proofread_git::{UncommittedSide, read_uncommitted, read_uncommitted_side};
use support::{Change, Fixture};

fn write(fixture: &Fixture, path: &str, content: impl AsRef<[u8]>) {
    let full = fixture.path().join(path);
    std::fs::create_dir_all(full.parent().expect("a parent")).expect("a directory");
    std::fs::write(full, content).expect("a working file");
}

fn stage(fixture: &Fixture, path: &str) {
    let mut index = fixture.repository().index().expect("an index");
    index.read(true).expect("the index on disk");
    index.add_path(std::path::Path::new(path)).expect("stage");
    index.write().expect("write the index");
}

fn files(fixture: &Fixture, side: UncommittedSide) -> Vec<ChangedFile> {
    read_uncommitted_side(fixture.path(), side)
        .expect("a readable checkout")
        .comparison()
        .files()
        .to_vec()
}

fn texts(file: &ChangedFile) -> (Option<&str>, Option<&str>) {
    (
        file.original()
            .version()
            .and_then(|side| side.content().as_text()),
        file.modified()
            .version()
            .and_then(|side| side.content().as_text()),
    )
}

#[test]
fn a_clean_checkout_has_nothing_uncommitted() {
    let fixture = Fixture::empty();
    let head = fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    let changes = read_uncommitted(fixture.path()).expect("a readable checkout");
    assert!(changes.is_empty());
    assert_eq!(changes.head(), Some(head.to_string().as_str()));
}

#[test]
fn a_file_changed_in_the_index_and_again_on_disk_is_in_both() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    write(&fixture, "a.txt", "two\n");
    stage(&fixture, "a.txt");
    write(&fixture, "a.txt", "three\n");
    write(&fixture, "new/b.txt", "untracked\n");

    let changes = read_uncommitted(fixture.path()).expect("a readable checkout");
    assert_eq!((changes.staged(), changes.unstaged()), (1, 2));
    assert_eq!(changes.conflicted(), 0);

    let staged = files(&fixture, UncommittedSide::Staged);
    assert_eq!(staged.len(), 1);
    assert_eq!(texts(&staged[0]), (Some("one\n"), Some("two\n")));

    let unstaged = files(&fixture, UncommittedSide::Unstaged);
    assert_eq!(unstaged.len(), 2);
    assert_eq!(texts(&unstaged[0]), (Some("two\n"), Some("three\n")));
    assert_eq!(unstaged[1].path(), "new/b.txt");
    assert_eq!(unstaged[1].status(), FileStatus::Added);
    assert_eq!(texts(&unstaged[1]), (None, Some("untracked\n")));
}

#[test]
fn reading_leaves_the_index_the_files_and_the_refs_alone() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    write(&fixture, "a.txt", "two\n");
    let before = (
        fixture.index_bytes(),
        fixture.worktree_bytes(),
        fixture.refs(),
    );
    let stored = git2::Oid::hash_object(git2::ObjectType::Blob, b"two\n").expect("a hash");
    read_uncommitted(fixture.path()).expect("a readable checkout");
    files(&fixture, UncommittedSide::Staged);
    files(&fixture, UncommittedSide::Unstaged);
    assert_eq!(
        before,
        (
            fixture.index_bytes(),
            fixture.worktree_bytes(),
            fixture.refs()
        )
    );
    assert!(
        !fixture.repository().odb().expect("objects").exists(stored),
        "a file on disk is not stored as an object to be read"
    );
}

#[test]
fn ignored_files_are_left_out() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text(".gitignore", "target/\n")]);
    write(&fixture, "target/out", "built\n");
    assert!(
        read_uncommitted(fixture.path())
            .expect("a readable checkout")
            .is_empty()
    );
}

#[test]
fn a_deleted_an_empty_and_a_binary_file_are_each_what_they_are() {
    let fixture = Fixture::empty();
    fixture.commit(
        "First",
        &[
            Change::Text("gone.txt", "here\n"),
            Change::Bytes("image.bin", &[0, 1, 2]),
        ],
    );
    std::fs::remove_file(fixture.path().join("gone.txt")).expect("delete");
    write(&fixture, "image.bin", [0, 9, 9, 9]);
    write(&fixture, "empty.txt", "");

    let files = files(&fixture, UncommittedSide::Unstaged);
    let named = |path: &str| {
        files
            .iter()
            .find(|file| file.path() == path)
            .unwrap_or_else(|| panic!("{path} is listed"))
    };
    assert_eq!(named("gone.txt").status(), FileStatus::Deleted);
    assert_eq!(texts(named("empty.txt")), (None, Some("")));
    let image = named("image.bin").modified().version().expect("a side");
    assert_eq!(image.content().bytes(), [0, 9, 9, 9]);
}

#[test]
fn a_last_line_without_a_newline_is_read_as_it_is() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\ntwo")]);
    write(&fixture, "a.txt", "zero\none\ntwo");
    assert_eq!(
        texts(&files(&fixture, UncommittedSide::Unstaged)[0]),
        (Some("one\ntwo"), Some("zero\none\ntwo"))
    );
    write(&fixture, "a.txt", "one\ntwo\n");
    assert_eq!(
        texts(&files(&fixture, UncommittedSide::Unstaged)[0]),
        (Some("one\ntwo"), Some("one\ntwo\n"))
    );
}

#[cfg(unix)]
#[test]
fn a_mode_change_alone_leaves_the_content_unchanged() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("run.sh", "true\n")]);
    std::fs::set_permissions(
        fixture.path().join("run.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("make it executable");
    let files = files(&fixture, UncommittedSide::Unstaged);
    assert_eq!(files.len(), 1);
    assert!(files[0].content_is_unchanged());
    let mode = |side: &proofread_comparison::FileSide| {
        side.version()
            .and_then(|side| side.mode().map(str::to_owned))
    };
    assert_eq!(mode(files[0].original()).as_deref(), Some("100644"));
    assert_eq!(mode(files[0].modified()).as_deref(), Some("100755"));
}

#[test]
fn a_converted_line_ending_is_not_a_change() {
    let fixture = Fixture::empty();
    fixture.commit(
        "First",
        &[
            Change::Text(".gitattributes", "*.txt text eol=crlf\n"),
            Change::Text("a.txt", "one\r\ntwo\r\n"),
        ],
    );
    write(&fixture, "a.txt", "one\r\n2\r\n");
    assert_eq!(
        texts(&files(&fixture, UncommittedSide::Unstaged)[0]),
        (Some("one\ntwo\n"), Some("one\n2\n"))
    );
}

#[test]
fn a_staged_rename_is_one_file() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("old.txt", "one\ntwo\nthree\n")]);
    std::fs::rename(
        fixture.path().join("old.txt"),
        fixture.path().join("new.txt"),
    )
    .expect("rename");
    stage(&fixture, "new.txt");
    let mut index = fixture.repository().index().expect("an index");
    index
        .remove_path(std::path::Path::new("old.txt"))
        .expect("unstage the old path");
    index.write().expect("write the index");

    assert_eq!(
        read_uncommitted(fixture.path())
            .expect("a readable checkout")
            .staged(),
        1
    );
    assert_eq!(
        files(&fixture, UncommittedSide::Staged)[0].status(),
        FileStatus::Renamed
    );
}

#[test]
fn a_repository_with_no_commit_has_its_staged_files_against_nothing() {
    let fixture = Fixture::empty();
    write(&fixture, "a.txt", "one\n");
    stage(&fixture, "a.txt");
    let changes = read_uncommitted(fixture.path()).expect("a readable checkout");
    assert_eq!((changes.staged(), changes.unstaged()), (1, 0));
    assert_eq!(changes.head(), None);
    assert_eq!(
        texts(&files(&fixture, UncommittedSide::Staged)[0]),
        (None, Some("one\n"))
    );
}

#[test]
fn a_file_in_conflict_is_counted_once_and_read_against_our_side() {
    let fixture = Fixture::empty();
    let base = fixture.commit("First", &[Change::Text("a.txt", "base\n")]);
    let theirs = fixture.commit_tree(
        "Theirs",
        fixture.tree(&[("a.txt", "theirs\n")]),
        &[base],
        Some("refs/heads/other"),
    );
    fixture.commit("Ours", &[Change::Text("a.txt", "ours\n")]);
    let repository = fixture.repository();
    let other = repository.find_annotated_commit(theirs).expect("a commit");
    repository
        .merge(&[&other], None, None)
        .expect("a merge that conflicts");

    let changes = read_uncommitted(fixture.path()).expect("a readable checkout");
    assert_eq!(
        (changes.staged(), changes.unstaged(), changes.conflicted()),
        (0, 0, 1)
    );
    assert!(files(&fixture, UncommittedSide::Staged).is_empty());
    let unstaged = files(&fixture, UncommittedSide::Unstaged);
    assert_eq!(unstaged.len(), 1);
    let (original, modified) = texts(&unstaged[0]);
    assert_eq!(original, Some("ours\n"));
    assert!(modified.is_some_and(|text| text.contains("<<<<<<<") && text.contains("theirs")));
}

#[test]
fn the_fingerprint_moves_with_the_changes_and_only_with_them() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    write(&fixture, "a.txt", "two\n");
    let read = || {
        read_uncommitted(fixture.path())
            .expect("a readable checkout")
            .fingerprint()
            .to_owned()
    };
    let first = read();
    assert_eq!(first, read());
    write(&fixture, "a.txt", "three\n");
    let edited = read();
    assert_ne!(first, edited);
    stage(&fixture, "a.txt");
    assert_ne!(edited, read());
}

#[test]
fn a_bare_repository_has_nothing_uncommitted() {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    git2::Repository::init_bare(dir.path()).expect("a bare repository");
    assert!(
        read_uncommitted(dir.path())
            .expect("a readable repository")
            .is_empty()
    );
}

mod snapshots {
    use super::*;
    use proofread_git::{
        TipMove, check_uncommitted, is_uncommitted_name, read_branch_comparison,
        snapshot_uncommitted,
    };

    fn dirty() -> Fixture {
        let fixture = Fixture::empty();
        fixture.commit(
            "First",
            &[
                Change::Text("a.txt", "one\n"),
                Change::Text("gone.txt", "here\n"),
            ],
        );
        write(&fixture, "a.txt", "two\n");
        stage(&fixture, "a.txt");
        write(&fixture, "a.txt", "three\n");
        write(&fixture, "new/b.txt", "untracked\n");
        std::fs::remove_file(fixture.path().join("gone.txt")).expect("delete");
        fixture
    }

    #[test]
    fn a_review_holds_every_file_as_it_is_on_disk() {
        let fixture = dirty();
        let head = fixture.head_oid().expect("a head").to_string();
        let request = snapshot_uncommitted(fixture.path()).expect("a snapshot");
        assert_eq!(request.base().id(), head);
        assert!(is_uncommitted_name(request.head().name()));
        assert!(!git2::Reference::is_valid_name(&format!(
            "refs/heads/{}",
            request.head().name()
        )));
        write(&fixture, "a.txt", "four\n");
        let review = read_branch_comparison(fixture.path(), &request).expect("the review");
        let files = review.comparison().files();
        let shown: Vec<_> = files
            .iter()
            .map(|file| (file.path(), texts(file)))
            .collect();
        assert_eq!(
            shown,
            [
                ("a.txt", (Some("one\n"), Some("three\n"))),
                ("gone.txt", (Some("here\n"), None)),
                ("new/b.txt", (None, Some("untracked\n"))),
            ]
        );
        assert!(review.commits().is_empty(), "a snapshot is no commit");
    }

    #[test]
    fn keeping_leaves_the_repository_as_it_was() {
        fn objects(fixture: &Fixture) -> Vec<git2::Oid> {
            let repository = git2::Repository::open(fixture.path()).expect("the repository");
            let mut found = Vec::new();
            repository
                .odb()
                .expect("objects")
                .foreach(|oid| {
                    found.push(*oid);
                    true
                })
                .expect("list the objects");
            found.sort();
            found
        }
        let fixture = dirty();
        let state = || {
            (
                fixture.index_bytes(),
                fixture.worktree_bytes(),
                fixture.refs(),
                objects(&fixture),
            )
        };
        let before = state();
        snapshot_uncommitted(fixture.path()).expect("a snapshot");
        assert_eq!(before, state());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = std::fs::metadata(fixture.path().join(".git/proofread"))
                .expect("the store")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn the_same_files_are_the_same_review_and_others_are_not() {
        let fixture = dirty();
        let request = snapshot_uncommitted(fixture.path()).expect("a snapshot");
        let check =
            || check_uncommitted(fixture.path(), request.base(), request.head()).expect("a look");
        assert!(!check().moved());
        write(&fixture, "a.txt", "three\n");
        stage(&fixture, "a.txt");
        assert!(!check().moved());

        write(&fixture, "a.txt", "four and more\n");
        let tips = check();
        assert_eq!(tips.base(), &TipMove::Same);
        let TipMove::Moved { to, .. } = tips.head() else {
            panic!("the files moved: {tips:?}");
        };
        let updated = proofread_git::BranchRequest::new(
            request.base().clone(),
            proofread_comparison::PinnedRevision::new(request.head().name(), to.as_str()),
            request.mode(),
        );
        let review = read_branch_comparison(fixture.path(), &updated).expect("the update");
        assert_eq!(
            texts(&review.comparison().files()[0]).1,
            Some("four and more\n")
        );
    }

    #[test]
    fn committing_everything_leaves_nothing_to_update_to() {
        let fixture = dirty();
        let request = snapshot_uncommitted(fixture.path()).expect("a snapshot");
        fixture.commit("All of it", &[]);
        let tips =
            check_uncommitted(fixture.path(), request.base(), request.head()).expect("a look");
        assert_eq!(tips.head(), &TipMove::Gone);
        assert!(snapshot_uncommitted(fixture.path()).is_err());
        read_branch_comparison(fixture.path(), &request).expect("the review");
    }

    #[test]
    fn a_linked_worktree_is_found_from_any_checkout() {
        let fixture = Fixture::empty();
        fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
        let elsewhere = tempfile::TempDir::new().expect("a temporary directory");
        let linked = elsewhere.path().join("side");
        fixture
            .repository()
            .worktree("side", &linked, None)
            .expect("a linked worktree");
        std::fs::write(linked.join("a.txt"), "in side\n").expect("an edit");
        let request = snapshot_uncommitted(&linked).expect("a snapshot");
        assert_eq!(request.head().name(), "uncommitted changes in side");
        let check =
            || check_uncommitted(fixture.path(), request.base(), request.head()).expect("a look");
        assert!(!check().moved());
        read_branch_comparison(fixture.path(), &request).expect("read from the main checkout");
        std::fs::remove_dir_all(&linked).expect("remove the worktree");
        assert_eq!(check().head(), &TipMove::Gone);
    }

    #[test]
    fn a_conflict_is_kept_with_its_markers() {
        let fixture = Fixture::empty();
        let base = fixture.commit("First", &[Change::Text("a.txt", "base\n")]);
        let theirs = fixture.commit_tree(
            "Theirs",
            fixture.tree(&[("a.txt", "theirs\n")]),
            &[base],
            Some("refs/heads/other"),
        );
        fixture.commit("Ours", &[Change::Text("a.txt", "ours\n")]);
        let repository = fixture.repository();
        let other = repository.find_annotated_commit(theirs).expect("a commit");
        repository.merge(&[&other], None, None).expect("a merge");
        let request = snapshot_uncommitted(fixture.path()).expect("a snapshot");
        let review = read_branch_comparison(fixture.path(), &request).expect("the review");
        let (_, modified) = texts(&review.comparison().files()[0]);
        assert!(modified.is_some_and(|text| text.contains("<<<<<<<")));
    }

    #[test]
    fn what_cannot_be_kept_says_why() {
        let fixture = Fixture::empty();
        write(&fixture, "a.txt", "one\n");
        let problem = snapshot_uncommitted(fixture.path()).expect_err("no commit yet");
        assert!(problem.message().contains("first commit"));

        fixture.commit("First", &[]);
        let large = std::fs::File::create(fixture.path().join("large.bin")).expect("a file");
        large.set_len(33 * 1024 * 1024).expect("a large file");
        let problem = snapshot_uncommitted(fixture.path()).expect_err("too large");
        assert!(problem.message().contains("large.bin"));
    }
}

#[test]
fn a_side_left_unloaded_is_read_whole_from_its_object_or_from_disk() {
    use proofread_git::{WholeSide, read_whole_side};

    let fixture = Fixture::empty();
    let old = vec![0_u8; 600 * 1024];
    let new = vec![1_u8; 700 * 1024];
    write(&fixture, "a.png", &old);
    stage(&fixture, "a.png");
    fixture.commit("First", &[Change::Text("b.txt", "one\n")]);
    write(&fixture, "a.png", &old);
    stage(&fixture, "a.png");
    write(&fixture, "a.png", &new);

    let files = files(&fixture, UncommittedSide::Unstaged);
    let picture = files
        .iter()
        .find(|file| file.path() == "a.png")
        .expect("the picture changed");
    let [before, after] = [picture.original(), picture.modified()]
        .map(|side| side.version().expect("both sides are there"));
    assert!(
        before.content().as_unloaded().is_some(),
        "too large to load"
    );
    assert!(after.content().as_unloaded().is_some(), "too large to load");
    assert_eq!(after.identity(), None, "nothing names what is on disk");

    let object = WholeSide::Object(before.identity().expect("an object").to_owned());
    let disk = WholeSide::OnDisk("a.png".to_owned());
    let read = |side: &WholeSide, most| read_whole_side(fixture.path(), side, most);
    assert_eq!(read(&object, 1024 * 1024).unwrap(), old);
    assert_eq!(read(&disk, 1024 * 1024).unwrap(), new);
    for side in [&object, &disk] {
        assert!(read(side, 1024).is_err(), "{side:?} is over the bound");
    }
    assert!(read(&WholeSide::OnDisk("gone.png".to_owned()), 1024).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/dev/zero", fixture.path().join("link.png")).expect("a link");
        assert!(read(&WholeSide::OnDisk("link.png".to_owned()), 1024).is_err());
    }
}
