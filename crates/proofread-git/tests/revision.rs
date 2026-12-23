mod support;

use std::path::Path;

use git2::{ObjectType, Oid};
use proofread_comparison::{BranchComparisonMode, Comparison, PinnedRevision, SnapshotId};
use proofread_git::{
    BranchRequest, UncommittedSide, WrittenTree, read_branch_comparison, read_commit,
    read_tree_file, read_uncommitted_side, snapshot_uncommitted, tree_in, tree_of, write_tree,
};
use support::{Change, Fixture};
use tempfile::TempDir;

const FILE: &str = "100644";
const LINK: &str = "120000";
const FOLDER: &str = "40000";

/// Written as bytes: libgit2 makes no tree with a name that is not safe.
fn raw_tree(fixture: &Fixture, entries: &[(&str, &[u8], Oid)]) -> Oid {
    let mut bytes = Vec::new();
    for (mode, name, id) in entries {
        bytes.extend_from_slice(mode.as_bytes());
        bytes.push(b' ');
        bytes.extend_from_slice(name);
        bytes.push(0);
        bytes.extend_from_slice(id.as_bytes());
    }
    fixture
        .repository()
        .odb()
        .expect("objects")
        .write(ObjectType::Tree, &bytes)
        .expect("a tree")
}

fn blob(fixture: &Fixture, text: &str) -> Oid {
    fixture.repository().blob(text.as_bytes()).expect("a blob")
}

fn written(fixture: &Fixture, tree: Oid) -> (TempDir, WrittenTree) {
    let folder = TempDir::new().expect("a folder");
    let written =
        write_tree(fixture.path(), &tree.to_string(), folder.path()).expect("a written tree");
    (folder, written)
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn tree_of_commit(fixture: &Fixture, commit: Oid) -> Oid {
    fixture
        .repository()
        .find_commit(commit)
        .expect("a commit")
        .tree_id()
}

fn trees(comparison: &Comparison) -> (Option<String>, Option<String>) {
    let tree = |id| tree_in(id).map(str::to_owned);
    (
        tree(comparison.original().id()),
        tree(comparison.modified().id()),
    )
}

#[test]
fn a_tree_is_written_as_it_is_whatever_its_attributes_ask_for() {
    let fixture = Fixture::empty();
    let commit = fixture.commit(
        "First",
        &[
            Change::Text(
                ".gitattributes",
                "hidden.txt export-ignore\nid.txt export-subst\n*.txt text eol=crlf\n",
            ),
            Change::Text("hidden.txt", "here\n"),
            Change::Text("id.txt", "$Format:%H$\n"),
            Change::Text("src/deep/lib.rs", "fn main() {}\n"),
            Change::Text("run.sh", "#!/bin/sh\n"),
            Change::Executable("run.sh"),
        ],
    );
    let (folder, tree) = written(&fixture, tree_of_commit(&fixture, commit));
    assert_eq!(
        tree,
        WrittenTree {
            files: 5,
            skipped: 0
        }
    );
    let read = |path: &str| std::fs::read_to_string(folder.path().join(path)).expect("a file");
    assert_eq!(read("hidden.txt"), "here\n");
    assert_eq!(read("id.txt"), "$Format:%H$\n");
    assert_eq!(read("src/deep/lib.rs"), "fn main() {}\n");
    // Windows has no such modes.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &str| {
            let found = std::fs::metadata(folder.path().join(path)).expect("a file");
            found.permissions().mode() & 0o777
        };
        assert_eq!(mode("run.sh"), 0o600, "nothing here is to be run");
        assert_eq!(mode("src"), 0o700);
    }
}

#[test]
fn a_name_that_is_not_one_plain_name_or_is_the_git_folder_is_skipped() {
    let fixture = Fixture::empty();
    let file = blob(&fixture, "x\n");
    let inner = raw_tree(&fixture, &[(FILE, b"config", file)]);
    let hostile: &[&[u8]] = &[
        b".",
        b"..",
        b"a/b",
        b"../out",
        b"/etc",
        b".git",
        b".GiT",
        b".git ",
        b".git. .",
        b"git~1",
        b"GIT~1",
        b".git::$INDEX_ALLOCATION",
        b".git\\config",
        ".g\u{200c}it".as_bytes(),
        "\u{feff}.git".as_bytes(),
        b"\xff\xfe",
        &[b'n'; 256],
    ];
    // What Windows takes for a path, a device or another name.
    let windows: &[&[u8]] = if cfg!(windows) {
        &[b"..\\out", b"a:b", b"CON", b"..."]
    } else {
        &[]
    };
    for name in hostile.iter().chain(windows) {
        for (mode, id) in [(FILE, file), (FOLDER, inner), (LINK, file)] {
            let tree = raw_tree(&fixture, &[(mode, name, id), (FILE, b"zz", file)]);
            let (folder, tree) = written(&fixture, tree);
            let name = String::from_utf8_lossy(name);
            assert_eq!((tree.files, tree.skipped), (1, 1), "{mode} {name}");
            assert_eq!(names(folder.path()), ["zz"], "{mode} {name}");
        }
    }
    let plain: &[&[u8]] = &[b".gitignore", b".github", b"git", b"git~2", b"..."];
    for name in plain.iter().filter(|name| !windows.contains(name)) {
        let (_folder, tree) = written(&fixture, raw_tree(&fixture, &[(FILE, name, file)]));
        assert_eq!(tree.files, 1, "{}", String::from_utf8_lossy(name));
    }
}

// Windows writes no links.
#[cfg(unix)]
#[test]
fn a_link_is_written_only_when_it_ends_in_the_tree() {
    let fixture = Fixture::empty();
    let file = blob(&fixture, "x\n");
    let link = |target: &str| blob(&fixture, target);
    let deep = raw_tree(
        &fixture,
        &[
            (FILE, b"file", file),
            (LINK, b"out", link("../../../out")),
            (LINK, b"up", link("../../top")),
        ],
    );
    let folder = raw_tree(&fixture, &[(FOLDER, b"deep", deep)]);
    let tree = raw_tree(
        &fixture,
        &[
            (LINK, b"absolute", link("/etc/passwd")),
            (LINK, b"dangling", link("nowhere")),
            (LINK, b"empty", link("")),
            (FOLDER, b"folder", folder),
            (LINK, b"good", link("folder/deep/file")),
            (LINK, b"loop", link("loop")),
            (LINK, b"near", link("folder/deep")),
            (LINK, b"parent", link("..")),
            // Lexically `./top`, but `near` leads two folders down.
            (LINK, b"through", link("near/../../top")),
            // Lexically inside too, and one folder too many through `near`.
            (LINK, b"through-out", link("folder/../near/../../../x")),
            (FILE, b"top", file),
            (LINK, b"via-absolute", link("absolute")),
        ],
    );
    let (written_to, tree) = written(&fixture, tree);
    assert_eq!(
        names(written_to.path()),
        ["folder", "good", "near", "through", "top"]
    );
    assert_eq!(
        names(&written_to.path().join("folder/deep")),
        ["file", "up"]
    );
    assert_eq!((tree.files, tree.skipped), (6, 8));
    for name in ["good", "through", "near/up"] {
        assert_eq!(
            std::fs::read_to_string(written_to.path().join(name)).expect("a followed link"),
            "x\n"
        );
    }
}

#[cfg(unix)]
#[test]
fn nothing_is_written_through_a_link_of_the_same_name() {
    let fixture = Fixture::empty();
    let outside = TempDir::new().expect("a folder");
    let file = blob(&fixture, "x\n");
    let inner = raw_tree(&fixture, &[(FILE, b"planted", file)]);
    let out = blob(&fixture, outside.path().to_str().expect("text"));
    let here = blob(&fixture, "b");
    let tree = raw_tree(
        &fixture,
        &[
            (LINK, b"a", out),
            (FOLDER, b"a", inner),
            (FILE, b"a", file),
            (FOLDER, b"b", inner),
            (LINK, b"c", here),
            (FOLDER, b"c", inner),
        ],
    );
    let (folder, tree) = written(&fixture, tree);
    assert!(names(outside.path()).is_empty());
    assert_eq!(names(&folder.path().join("b")), ["planted"]);
    assert_eq!((tree.files, tree.skipped), (2, 4));
}

#[test]
fn a_submodule_and_a_mode_that_git_does_not_write_are_skipped() {
    let fixture = Fixture::empty();
    let file = blob(&fixture, "x\n");
    let elsewhere = Oid::from_str("1234567890123456789012345678901234567890").unwrap();
    let tree = raw_tree(
        &fixture,
        &[
            (FILE, b"a", file),
            ("20644", b"device", file),
            ("160000", b"module", elsewhere),
        ],
    );
    let (folder, tree) = written(&fixture, tree);
    assert_eq!(names(folder.path()), ["a"]);
    assert_eq!((tree.files, tree.skipped), (1, 2));
}

#[test]
fn only_an_empty_folder_and_a_full_tree_id_are_taken() {
    let fixture = Fixture::empty();
    let commit = fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    let tree = tree_of_commit(&fixture, commit).to_string();
    let folder = TempDir::new().expect("a folder");
    for bad in ["", "HEAD", &tree[..12], "--all", &commit.to_string()] {
        assert!(
            write_tree(fixture.path(), bad, folder.path()).is_err(),
            "{bad}"
        );
    }
    let link = folder.path().join("link");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(TempDir::new().unwrap().keep(), &link).unwrap();
        assert!(write_tree(fixture.path(), &tree, &link).is_err());
    }
    // What fills the folder, where no link is made.
    #[cfg(not(unix))]
    std::fs::write(&link, "").unwrap();
    assert!(write_tree(fixture.path(), &tree, &folder.path().join("missing")).is_err());
    assert!(
        write_tree(fixture.path(), &tree, folder.path()).is_err(),
        "it is not empty any more"
    );
}

#[test]
fn a_file_that_is_missing_from_the_repository_is_named() {
    let fixture = Fixture::empty();
    let file = blob(&fixture, "gone\n");
    let tree = raw_tree(&fixture, &[(FILE, b"gone.txt", file)]);
    fixture.remove_loose_object(file);
    let folder = TempDir::new().expect("a folder");
    let problem = write_tree(fixture.path(), &tree.to_string(), folder.path()).unwrap_err();
    assert!(
        problem.message().starts_with("gone.txt is not in"),
        "{problem}"
    );
}

#[test]
fn one_file_is_read_by_its_path_and_through_no_link() {
    let fixture = Fixture::empty();
    let file = blob(&fixture, "text\n");
    let large = blob(&fixture, &"a".repeat(2049));
    let inner = raw_tree(&fixture, &[(FILE, b"a.txt", file), (FILE, b"b.txt", large)]);
    let target = blob(&fixture, "folder");
    let tree = raw_tree(
        &fixture,
        &[(FOLDER, b"folder", inner), (LINK, b"link", target)],
    );
    let read = |path: &str, most| read_tree_file(fixture.path(), &tree.to_string(), path, most);
    assert_eq!(read("folder/a.txt", 5).expect("a file"), b"text\n");
    assert!(read("folder/a.txt", 4).is_err());
    assert_eq!(
        read("folder/b.txt", 2048).unwrap_err().message(),
        "folder/b.txt can't be shown: it is larger than 2 KB."
    );
    for path in [
        "",
        "/folder/a.txt",
        "folder",
        "folder/",
        "folder/../folder/a.txt",
        "folder/a.txt/b",
        "link",
        "link/a.txt",
        "missing",
    ] {
        assert!(read(path, 100).is_err(), "{path}");
    }
}

#[test]
fn the_tree_of_a_commit_that_is_not_there_is_none() {
    let fixture = Fixture::empty();
    let commit = fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    let tree = tree_of_commit(&fixture, commit).to_string();
    assert_eq!(
        tree_of(fixture.path(), &commit.to_string()).expect("a commit"),
        Some(tree)
    );
    assert_eq!(tree_of(fixture.path(), &"12".repeat(20)).unwrap(), None);
    assert!(tree_of(fixture.path(), &commit.to_string()[..10]).is_err());
}

#[test]
fn only_a_side_that_is_a_tree_names_one() {
    let id = "ab".repeat(20);
    let of = |text: String| tree_in(&SnapshotId::new(text)).map(str::to_owned);
    assert_eq!(of(format!("git/tree/{id}")), Some(id.clone()));
    for other in [
        "git/empty-tree".to_owned(),
        format!("git/index/{id}"),
        format!("git/files/{id}"),
        format!("git/tree/{id}/more"),
        format!("git/tree/{}", &id[..39]),
        format!("forge/original/git/tree/{id}"),
    ] {
        assert_eq!(of(other.clone()), None, "{other}");
    }
}

#[test]
fn each_kind_of_review_names_the_trees_it_shows() {
    let fixture = Fixture::empty();
    let root = fixture.commit("Root", &[Change::Text("a.txt", "root\n")]);
    let topic = fixture.commit_tree("Topic", fixture.tree(&[("t.txt", "t\n")]), &[root], None);
    let main = fixture.commit("Main", &[Change::Text("a.txt", "main\n")]);
    let tree = |commit| Some(tree_of_commit(&fixture, commit).to_string());

    let commit = read_commit(fixture.path(), &main.to_string()).unwrap();
    assert_eq!(trees(commit.comparison()), (tree(root), tree(main)));
    let first = read_commit(fixture.path(), &root.to_string()).unwrap();
    assert_eq!(trees(first.comparison()), (None, tree(root)));

    for (mode, original) in [
        (BranchComparisonMode::MergeBase, root),
        (BranchComparisonMode::TipToTip, main),
    ] {
        let request = BranchRequest::new(
            PinnedRevision::new("main", main.to_string()),
            PinnedRevision::new("topic", topic.to_string()),
            mode,
        );
        let branch = read_branch_comparison(fixture.path(), &request).unwrap();
        assert_eq!(trees(branch.comparison()), (tree(original), tree(topic)));
    }

    std::fs::write(fixture.path().join("a.txt"), "changed\n").unwrap();
    let side = |side| {
        let review = read_uncommitted_side(fixture.path(), side).unwrap();
        trees(review.comparison())
    };
    assert_eq!(side(UncommittedSide::Staged), (tree(main), None));
    assert_eq!(side(UncommittedSide::Unstaged), (None, None));
}

#[test]
fn the_tree_of_uncommitted_files_is_written_too() {
    let fixture = Fixture::empty();
    fixture.commit("First", &[Change::Text("a.txt", "one\n")]);
    std::fs::write(fixture.path().join("a.txt"), "two\n").unwrap();
    std::fs::write(fixture.path().join("new.txt"), "new\n").unwrap();
    let request = snapshot_uncommitted(fixture.path()).expect("a snapshot");
    let tree = tree_of(fixture.path(), request.head().id())
        .expect("a commit")
        .expect("the snapshot");
    let review = read_branch_comparison(fixture.path(), &request).unwrap();
    assert_eq!(trees(review.comparison()).1, Some(tree.clone()));

    let folder = TempDir::new().expect("a folder");
    write_tree(fixture.path(), &tree, folder.path()).expect("a written tree");
    assert_eq!(names(folder.path()), ["a.txt", "new.txt"]);
    assert_eq!(
        read_tree_file(fixture.path(), &tree, "a.txt", 100).unwrap(),
        b"two\n"
    );
}
