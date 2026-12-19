mod support;

use std::collections::HashSet;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use proofread_git::{
    BranchRequest, Copies, OldCopies, clear_copies, read_branch_comparison, read_copies,
    snapshot_uncommitted, use_copy,
};
use support::{Change, Fixture};

const NONE: [&str; 0] = [];

fn kept(ids: impl IntoIterator<Item = impl Into<String>>) -> HashSet<String> {
    ids.into_iter().map(Into::into).collect()
}

fn start() -> Fixture {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    std::fs::write(fixture.path().join("same.txt"), "the same in every copy\n").expect("a file");
    fixture
}

fn copy(fixture: &Fixture, text: &str) -> BranchRequest {
    std::fs::create_dir_all(fixture.path().join("in")).expect("a folder");
    std::fs::write(fixture.path().join("in/b.txt"), text).expect("a file");
    snapshot_uncommitted(fixture.path()).expect("a copy")
}

fn found(fixture: &Fixture, ids: &[&str]) -> Copies {
    let copies = read_copies(fixture.path(), &kept(ids.iter().copied()));
    copies.expect("the copies").expect("there are some")
}

fn store(fixture: &Fixture) -> PathBuf {
    fixture.path().join(".git/proofread/snapshots")
}

fn files(fixture: &Fixture) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![store(fixture).join("objects")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("a folder").flatten() {
            let kind = entry.file_type().expect("its kind");
            match kind.is_dir() && entry.file_name() != "info" {
                true => folders.push(entry.path()),
                false if kind.is_file() => files.push(entry.path()),
                false => {}
            }
        }
    }
    files
}

fn opens(fixture: &Fixture, request: &BranchRequest) -> bool {
    read_branch_comparison(fixture.path(), request).is_ok()
}

#[test]
fn a_repository_with_no_copies_has_none_and_gets_no_folder() {
    let fixture = start();
    assert_eq!(read_copies(fixture.path(), &kept(NONE)), Ok(None));
    assert!(!fixture.path().join(".git/proofread").exists());
    assert!(clear_copies(fixture.path(), &OldCopies::default(), &kept(NONE)).is_err());
}

#[test]
fn old_copies_go_with_all_that_only_they_have() {
    let fixture = start();
    let before = (fixture.refs(), fixture.index_bytes());
    let first = copy(&fixture, "first\n");
    let second = copy(&fixture, "second\n");
    let last = copy(&fixture, "last\n");
    let copies = found(&fixture, &[second.head().id()]);
    assert_eq!(copies.count, 3);
    assert_eq!(copies.old.count(), 1, "one is kept and one was made last");
    let on_disk = |fixture: &Fixture| -> u64 {
        let sizes = files(fixture).into_iter();
        sizes
            .map(|file| file.metadata().expect("its size").len())
            .sum()
    };
    assert_eq!(copies.size, on_disk(&fixture));

    let cleared = clear_copies(fixture.path(), &copies.old, &kept([second.head().id()]))
        .expect("they can be deleted");
    assert_eq!((cleared.copies, cleared.failed), (1, 0));
    assert_eq!(cleared.size, copies.old.size());
    assert_eq!(on_disk(&fixture), copies.size - cleared.size);
    assert!(!opens(&fixture, &first));
    assert!(opens(&fixture, &second) && opens(&fixture, &last));
    assert_eq!(before, (fixture.refs(), fixture.index_bytes()));
    assert!(found(&fixture, &[second.head().id()]).old.is_empty());
    // The same files are the same copy again.
    assert_eq!(copy(&fixture, "first\n").head().id(), first.head().id());
    assert!(opens(&fixture, &first));
}

#[test]
fn a_copy_that_is_used_is_not_old_until_it_is_let_go() {
    let fixture = start();
    let first = copy(&fixture, "first\n");
    copy(&fixture, "second\n");
    let listed = found(&fixture, &[]).old;
    assert_eq!(listed.count(), 1);
    // Opened after the question was asked.
    let used = use_copy(fixture.path(), first.head().id()).expect("it is there");
    assert_eq!(used.id(), first.head().id());
    assert!(found(&fixture, &[]).old.is_empty());
    let cleared = clear_copies(fixture.path(), &listed, &kept(NONE)).expect("nothing to do");
    assert_eq!((cleared.copies, cleared.size, cleared.failed), (0, 0, 0));
    assert!(opens(&fixture, &first));
    copy(&fixture, "third\n");
    let third = copy(&fixture, "fourth\n");
    // What was read last is held too, and reading another lets go of it.
    drop(used);
    assert!(!clear_is_possible(&fixture, &first));
    assert!(opens(&fixture, &third));
    assert!(clear_is_possible(&fixture, &first));
}

fn clear_is_possible(fixture: &Fixture, request: &BranchRequest) -> bool {
    let all = found(fixture, &[]).old.count();
    found(fixture, &[request.head().id()]).old.count() < all
}

#[test]
fn only_what_was_listed_goes() {
    let fixture = start();
    copy(&fixture, "first\n");
    copy(&fixture, "second\n");
    let listed = found(&fixture, &[]).old;
    let second = copy(&fixture, "second\n");
    copy(&fixture, "third\n");
    copy(&fixture, "fourth\n");
    assert_eq!(found(&fixture, &[]).old.count(), 3);
    let cleared = clear_copies(fixture.path(), &listed, &kept(NONE)).expect("the first");
    assert_eq!(cleared.copies, 1);
    assert!(opens(&fixture, &second), "it was not listed");
}

#[test]
fn a_copy_that_cannot_be_read_is_not_kept_for_its_review() {
    let fixture = start();
    let first = copy(&fixture, "first\n");
    copy(&fixture, "second\n");
    assert!(found(&fixture, &[first.head().id()]).old.is_empty());
    let tree = git2::Repository::open_bare(store(&fixture))
        .and_then(|store| {
            let id = git2::Oid::from_str(first.head().id())?;
            Ok(store.find_commit(id)?.tree_id().to_string())
        })
        .expect("its tree");
    let (folder, name) = tree.split_at(2);
    std::fs::remove_file(store(&fixture).join("objects").join(folder).join(name)).expect("gone");
    assert_eq!(found(&fixture, &[first.head().id()]).old.count(), 1);
}

#[test]
fn what_is_not_a_copy_stays() {
    let fixture = start();
    copy(&fixture, "first\n");
    let repository = git2::Repository::open_bare(store(&fixture)).expect("the store");
    let blob = repository.blob(b"somebody else's\n").expect("a file");
    let mut tree = repository.treebuilder(None).expect("a tree");
    tree.insert("theirs", blob, 0o100_644)
        .expect("a file in it");
    let tree = repository
        .find_tree(tree.write().expect("a tree"))
        .expect("the tree");
    let author = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1, 0));
    let author = author.expect("an author");
    let theirs = repository
        .commit(None, &author, &author, "Theirs", &tree, &[])
        .expect("a commit of somebody else");
    let note = store(&fixture).join("objects/note.txt");
    std::fs::write(&note, "mine").expect("a file");
    copy(&fixture, "second\n");
    let copies = found(&fixture, &[]);
    assert_eq!((copies.count, copies.old.count()), (2, 1));
    let cleared = clear_copies(fixture.path(), &copies.old, &kept(NONE)).expect("cleared");
    assert_eq!((cleared.copies, cleared.failed), (1, 0));
    let repository = git2::Repository::open_bare(store(&fixture)).expect("the store");
    assert!(repository.find_commit(theirs).is_ok());
    assert!(repository.find_blob(blob).is_ok());
    assert!(note.exists());
}

#[test]
fn links_are_not_followed() {
    let fixture = start();
    let first = copy(&fixture, "first\n");
    copy(&fixture, "second\n");
    let listed = found(&fixture, &[]).old;
    let elsewhere = tempfile::TempDir::new().expect("a temporary directory");
    let (folder, name) = first.head().id().split_at(2);
    let folder = store(&fixture).join("objects").join(folder);
    let moved = elsewhere.path().join("moved");
    std::fs::rename(&folder, &moved).expect("moved");
    symlink(&moved, &folder).expect("a link");
    let cleared = clear_copies(fixture.path(), &listed, &kept(NONE)).expect("looked");
    assert_eq!(cleared.copies, 0);
    assert!(moved.join(name).exists());

    let whole = fixture.path().join(".git/proofread");
    let moved = elsewhere.path().join("whole");
    std::fs::rename(&whole, &moved).expect("moved");
    symlink(&moved, &whole).expect("a link");
    assert!(read_copies(fixture.path(), &kept(NONE)).is_err());
    assert!(clear_copies(fixture.path(), &listed, &kept(NONE)).is_err());
}

#[test]
fn what_cannot_be_deleted_is_counted_and_can_be_tried_again() {
    let protect = |path: &Path, mode| {
        std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).expect("set the mode");
    };
    let fixture = start();
    let first = copy(&fixture, "first\n");
    copy(&fixture, "second\n");
    let listed = found(&fixture, &[]).old;

    // Of the copy itself: all of it stays, and it can be read.
    let folder_of = |id: &str| store(&fixture).join("objects").join(&id[..2]);
    protect(&folder_of(first.head().id()), 0o555);
    let cleared = clear_copies(fixture.path(), &listed, &kept(NONE)).expect("looked");
    protect(&folder_of(first.head().id()), 0o755);
    assert_eq!((cleared.copies, cleared.size, cleared.failed), (0, 0, 1));
    assert!(cleared.why.is_some_and(|why| why.contains("ermission")));
    assert!(opens(&fixture, &first));

    // Of a file in it: the rest goes, and what is left can be deleted later.
    copy(&fixture, "third\n");
    let blob = git2::Oid::hash_object(git2::ObjectType::Blob, b"first\n").expect("its id");
    let blob = blob.to_string();
    let other = fixture.commit("Second", &[]);
    let head = proofread_comparison::PinnedRevision::new("HEAD", other.to_string());
    let plain = BranchRequest::new(head.clone(), head, first.mode());
    assert!(
        opens(&fixture, &plain),
        "nothing is held for the first copy"
    );
    let listed = found(&fixture, &[]).old;
    protect(&folder_of(&blob), 0o555);
    let cleared = clear_copies(fixture.path(), &listed, &kept(NONE)).expect("looked");
    protect(&folder_of(&blob), 0o755);
    assert!(cleared.failed >= 1, "{cleared:?}");
    let left = found(&fixture, &[]).old;
    assert!(!left.is_empty() && left.size() > 0, "{left:?}");
    let cleared = clear_copies(fixture.path(), &left, &kept(NONE)).expect("the rest");
    assert_eq!(cleared.failed, 0);
    assert!(found(&fixture, &[]).old.is_empty());
}

#[test]
fn a_copy_is_made_after_the_one_who_deletes_is_done() {
    let fixture = start();
    copy(&fixture, "first\n");
    let lock = std::fs::File::options()
        .write(true)
        .open(fixture.path().join(".git/proofread/lock"))
        .expect("the lock");
    lock.lock().expect("it is free");
    let path = fixture.path().to_owned();
    std::fs::write(path.join("in/b.txt"), "second\n").expect("a file");
    let (done, is_done) = std::sync::mpsc::channel();
    let maker = std::thread::spawn(move || {
        let made = snapshot_uncommitted(path);
        done.send(()).expect("somebody listens");
        made.expect("a copy")
    });
    let wait = std::time::Duration::from_millis(200);
    assert!(is_done.recv_timeout(wait).is_err(), "it waits");
    drop(lock);
    let second = maker.join().expect("the copy");
    assert!(opens(&fixture, &second));
}
