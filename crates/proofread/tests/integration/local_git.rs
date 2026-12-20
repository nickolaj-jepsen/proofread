use crate::support;
use proofread_ui_repositories::graph::ref_colour;
use proofread_ui_repositories::identity as history_identity;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Background, Bounds, Pixels, Role, TestAppContext, Window, px,
};
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
    repository: git2::Repository,
}

impl Fixture {
    fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self { dir, repository }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) -> git2::Oid {
        let bytes: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(path, content)| (*path, content.as_bytes()))
            .collect();
        self.commit_bytes(message, &bytes)
    }

    fn commit_bytes(&self, message: &str, files: &[(&str, &[u8])]) -> git2::Oid {
        for (path, content) in files {
            let full = self.path().join(path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("a fixture directory");
            }
            std::fs::write(full, content).expect("a fixture file");
        }
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    fn branch_at(&self, name: &str, oid: git2::Oid) {
        self.repository
            .reference(name, oid, true, "fixture ref")
            .expect("a fixture reference");
    }

    /// The graph's order is a fact of the repository, so a fixture that asserts
    /// a row order states distinct times instead of relying on a tie.
    fn commit_on_at(
        &self,
        reference: &str,
        message: &str,
        files: &[(&str, &str)],
        seconds: i64,
    ) -> git2::Oid {
        for (path, content) in files {
            let full = self.path().join(path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("a fixture directory");
            }
            std::fs::write(full, content).expect("a fixture file");
        }
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(seconds, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .find_reference(reference)
            .ok()
            .and_then(|tip| tip.peel_to_commit().ok())
            .or_else(|| {
                (reference == "HEAD")
                    .then(|| self.repository.head().ok()?.peel_to_commit().ok())
                    .flatten()
            });
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    fn merge_on(
        &self,
        reference: &str,
        first: git2::Oid,
        second: git2::Oid,
        message: &str,
        seconds: i64,
    ) -> git2::Oid {
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(seconds, 60),
        )
        .expect("a signature");
        let first = self.repository.find_commit(first).expect("a merge parent");
        let second = self.repository.find_commit(second).expect("a merge parent");
        let tree = first.tree().expect("a merge tree");
        self.repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                message,
                &tree,
                &[&first, &second],
            )
            .expect("a merge commit")
    }

    #[cfg(unix)]
    fn write_raw(&self, path: &[u8], bytes: &[u8]) {
        let full = self.path().join(raw_path(path));
        std::fs::create_dir_all(full.parent().expect("a fixture directory"))
            .expect("a fixture directory");
        std::fs::write(full, bytes).expect("write a raw-path fixture file");
    }

    #[cfg(unix)]
    fn remove_raw(&self, path: &[u8]) {
        std::fs::remove_file(self.path().join(raw_path(path)))
            .expect("delete a raw-path fixture file");
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.path().join(path)).expect("delete a fixture file");
    }

    #[cfg(unix)]
    fn make_executable(&self, path: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let permissions = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(self.path().join(path), permissions)
            .expect("make a fixture file executable");
    }

    fn write_text(&self, path: &str, content: &str) {
        let full = self.path().join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("a fixture directory");
        }
        std::fs::write(full, content).expect("a fixture file");
    }

    fn stage_all(&self) {
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
    }

    fn commit_staged(&self, message: &str) -> git2::Oid {
        let tree_id = {
            let mut index = self.repository.index().expect("a fixture index");
            let tree = index.write_tree().expect("a fixture tree");
            index.write().expect("write the fixture index");
            tree
        };
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    fn head(&self) -> git2::Oid {
        self.repository
            .head()
            .expect("a head")
            .target()
            .expect("a head target")
    }

    fn tree(&self, files: &[(&str, &str)]) -> git2::Oid {
        let mut builder = self
            .repository
            .treebuilder(None)
            .expect("a fixture tree builder");
        for (path, content) in files {
            let blob = self
                .repository
                .blob(content.as_bytes())
                .expect("a fixture blob");
            builder
                .insert(*path, blob, 0o100644)
                .expect("a fixture tree entry");
        }
        builder.write().expect("a fixture tree")
    }

    /// `None` leaves every ref alone, which is how the fixture makes a commit
    /// reachable only as one parent of a merge.
    fn commit_tree(
        &self,
        message: &str,
        tree: git2::Oid,
        parents: &[git2::Oid],
        reference: Option<&str>,
    ) -> git2::Oid {
        let tree = self.repository.find_tree(tree).expect("a fixture tree");
        let parents: Vec<git2::Commit<'_>> = parents
            .iter()
            .map(|oid| self.repository.find_commit(*oid).expect("a fixture parent"))
            .collect();
        let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
        let signature = self.signature();
        self.repository
            .commit(
                reference,
                &signature,
                &signature,
                message,
                &tree,
                &parent_refs,
            )
            .expect("a fixture commit")
    }

    fn signature(&self) -> git2::Signature<'static> {
        git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature")
    }

    /// The fixture writes loose objects only, and this is a temporary
    /// repository: nothing else in the workflow reads the object again.
    fn remove_loose_object(&self, oid: git2::Oid) {
        let id = oid.to_string();
        let path = self
            .repository
            .path()
            .join("objects")
            .join(&id[..2])
            .join(&id[2..]);
        std::fs::remove_file(&path)
            .unwrap_or_else(|error| panic!("remove the loose object {}: {error}", path.display()));
    }

    fn refs(&self) -> Vec<(String, git2::Oid)> {
        let mut refs: Vec<(String, git2::Oid)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or("").to_owned(),
                    reference.target().unwrap_or(git2::Oid::ZERO_SHA1),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    fn index_bytes(&self) -> Vec<u8> {
        std::fs::read(self.repository.path().join("index")).expect("the index")
    }

    fn worktree_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(self.path(), self.path(), &mut files);
        files.sort();
        files
    }

    fn has_empty_tree_object(&self) -> bool {
        self.repository.odb().expect("an object database").exists(
            git2::Oid::from_str("4b825dc642cb6eb9a060e54bf8d69288fbee4904").expect("a tree"),
        )
    }
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(bytes) = std::fs::read(&path) {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                bytes,
            ));
        }
    }
}

struct Commits {
    root: git2::Oid,
    second: git2::Oid,
    head: git2::Oid,
}

fn history_fixture() -> (Fixture, Commits) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace\n\nAdd the manifest and the first window.",
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/proofread\"]\n",
            ),
            ("notes.txt", "alpha\nbeta\n"),
        ],
    );
    let second = fixture.commit(
        "Split the workspace",
        &[
            (
                "src/view.rs",
                "//! The production view.\npub const HISTORY_MIN_WIDTH: f32 = 15.0;\n",
            ),
            ("notes.txt", "alpha\nBETA\n"),
        ],
    );
    let head = fixture.commit(
        "Add the diff region",
        &[(
            "src/detail.rs",
            "pub fn render() -> &'static str {\n    \"diff\"\n}\n",
        )],
    );
    (fixture, Commits { root, second, head })
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    support::run_command(window, cx, "switch repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// The repository read and the comparison preparation happen on the background
/// executor, so the test waits for that outcome instead of assuming a frame is
/// enough. The bound is wall-clock, not a frame count: a loaded machine (or a
/// sandbox running this binary's tests on two cores) reaches the same outcome
/// more slowly, and the assertion under test is the outcome, not the speed.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window, &mut gpui_kit::App) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window, cx)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let diagnostics = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let context = window
                .find("proofread-context")
                .label()
                .unwrap_or("")
                .to_owned();
            let markers = [
                "proofread-repository-opening",
                "proofread-repository-unborn",
                "proofread-repository-unusable",
                "proofread-repository-loading",
                "proofread-history-empty",
                "proofread-comparison-loading",
                "proofread-detail-error",
            ]
            .iter()
            .map(|id| {
                window.try_find(*id).map_or_else(
                    || format!("{id}(absent)"),
                    |element| format!("{id}({:?})", element.label().unwrap_or_default()),
                )
            })
            .collect::<Vec<_>>();
            let first = window
                .find_all_by_role(Role::ListItem)
                .first()
                .and_then(|element| element.label().map(str::to_owned))
                .unwrap_or_default();
            format!(
                "context={context:?} markers={markers:?} rows={} first={first:?}",
                window.find_all_by_role(Role::ListItem).len()
            )
        })
        .unwrap_or_else(|error| format!("window gone: {error}"));
    panic!("the workspace did not reach the expected state within 30 s: {diagnostics}");
}

struct Merged {
    root: git2::Oid,
    main_side: git2::Oid,
    side_side: git2::Oid,
    docs_side: git2::Oid,
    merge: git2::Oid,
}

impl Merged {
    fn parents(&self) -> [git2::Oid; 3] {
        [self.main_side, self.side_side, self.docs_side]
    }
}

/// Each parent keeps a file neither other parent has, and the merge adds a
/// resolution no parent has, so choosing a different parent has to recompute
/// different content rather than relabel one comparison.
fn merge_fixture() -> (Fixture, Merged) {
    let fixture = Fixture::empty();
    let root = fixture.commit("Open the workspace", &[("base.txt", "base\n")]);
    let main_side = fixture.commit("Add the main side", &[("main.txt", "main side only\n")]);
    // The other sides exist only in the object store, so the checkout stays on
    // `main` and the merge is the commit the workspace selects first.
    let side_side = {
        let tree = fixture.tree(&[("base.txt", "base\n"), ("side.txt", "side branch only\n")]);
        fixture.commit_tree("Add the side branch", tree, &[root], None)
    };
    let docs_side = {
        let tree = fixture.tree(&[("base.txt", "base\n"), ("docs.txt", "docs branch only\n")]);
        fixture.commit_tree("Add the docs branch", tree, &[root], None)
    };
    let merge_tree = fixture.tree(&[
        ("base.txt", "base\n"),
        ("main.txt", "main side only\n"),
        ("side.txt", "side branch only\n"),
        ("docs.txt", "docs branch only\n"),
        ("resolution.txt", "resolution kept by the merge\n"),
    ]);
    let merge = fixture.commit_tree(
        "Merge every side",
        merge_tree,
        &[main_side, side_side, docs_side],
        Some("HEAD"),
    );
    support::match_files_to_head(&fixture.repository);
    (
        fixture,
        Merged {
            root,
            main_side,
            side_side,
            docs_side,
            merge,
        },
    )
}

struct WideMerge {
    merge: git2::Oid,
    parents: Vec<git2::Oid>,
}

/// Every side changes the same file to its own literal content, and the merge
/// resolves it, so each parent's comparison shows exactly one changed file whose
/// original side names that parent — readable at any window size.
fn wide_merge_fixture() -> (Fixture, WideMerge) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[("base.txt", "base\n"), ("notes.txt", "base\n")],
    );
    let sides = [
        ("main side only\n", "Add the main side"),
        ("side branch only\n", "Add the side branch"),
        ("docs branch only\n", "Add the docs branch"),
        ("tests branch only\n", "Add the tests branch"),
        ("bench branch only\n", "Add the bench branch"),
    ];
    let mut parents = Vec::new();
    for (index, (content, message)) in sides.iter().enumerate() {
        let tree = fixture.tree(&[("base.txt", "base\n"), ("notes.txt", content)]);
        let reference = if index == 0 { Some("HEAD") } else { None };
        parents.push(fixture.commit_tree(message, tree, &[root], reference));
    }
    let merge_tree = fixture.tree(&[
        ("base.txt", "base\n"),
        ("notes.txt", "resolved by the merge\n"),
    ]);
    let merge = fixture.commit_tree("Merge every side", merge_tree, &parents, Some("HEAD"));
    support::match_files_to_head(&fixture.repository);
    (fixture, WideMerge { merge, parents })
}

fn short(oid: &git2::Oid) -> String {
    oid.to_string()[..7].to_owned()
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

#[gpui_kit::test]
fn a_merge_offers_every_parent_and_starts_with_the_first(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    settle_until(cx, handle, |window, _| {
        window
            .try_find(proofread::identity::parent_choice(
                &row,
                &merged.parents()[0].to_string(),
            ))
            .is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(
                format!(
                    "{} · first parent → {}",
                    short(&merged.main_side),
                    short(&merged.merge)
                )
                .as_str()
            )
        );

        for (index, parent) in merged.parents().iter().enumerate() {
            let choice = window.find(proofread::identity::parent_choice(
                &row,
                &parent.to_string(),
            ));
            assert_eq!(
                choice.label(),
                Some(
                    format!("Compare with parent {} of 3 · {}", index + 1, short(parent)).as_str()
                ),
                "parent {} of 3 is offered by its own identity",
                index + 1
            );
            assert_eq!(
                choice.checked(),
                Some(index == 0),
                "parent {} of 3 is {}",
                index + 1,
                if index == 0 {
                    "the baseline"
                } else {
                    "not the baseline"
                }
            );
        }

        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "side branch only"),
            "the first parent's comparison shows what that parent lacks"
        );
        assert!(
            visible_label(window, "docs branch only"),
            "every side the merge brought in is shown"
        );
        assert!(
            !visible_label(window, "main side only"),
            "the first parent already has its own file"
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3")
        );

        window.click(
            history_identity::commit_row(&proofread_git_comparison(&merged.docs_side)),
            cx,
        );
    })
    .expect("the merge's parent choices");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.ends_with(&short(&merged.docs_side)))
    });
    cx.update_window(handle, |_, window, cx| {
        let row = proofread_git_comparison(&merged.docs_side);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(format!("{} → {}", short(&merged.root), short(&merged.docs_side)).as_str()),
            "a single-parent commit names its parent without a choice"
        );
        assert!(
            window
                .try_find(proofread::identity::parent_choice(
                    &row,
                    &merged.root.to_string()
                ))
                .is_none(),
            "a single-parent commit has no parent choices"
        );
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&merged.root)),
            cx,
        );
    })
    .expect("the single-parent commit");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.starts_with("Empty tree → "))
    });
    cx.update_window(handle, |_, window, _| {
        let row = proofread_git_comparison(&merged.root);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(format!("Empty tree → {}", short(&merged.root)).as_str())
        );
        assert!(
            window
                .try_find(proofread::identity::parent_choice(
                    &row,
                    &merged.root.to_string()
                ))
                .is_none(),
            "a root commit has no parent to choose"
        );
    })
    .expect("the root commit's ordinary target");
}

#[gpui_kit::test]
fn choosing_another_parent_reviews_that_parents_changes_without_mutating_anything(
    cx: &mut TestAppContext,
) {
    let (fixture, merged) = merge_fixture();
    let refs_before = fixture.refs();
    let head_before = fixture.head();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();
    let empty_tree_before = fixture.has_empty_tree_object();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let choice = |parent: &git2::Oid| proofread::identity::parent_choice(&row, &parent.to_string());

    cx.update_window(handle, |_, window, cx| {
        window.click(choice(&parents[1]), cx);
    })
    .expect("choose the second parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| {
                label
                    == format!(
                        "{} · second parent → {}",
                        short(&parents[1]),
                        short(&merged.merge)
                    )
            })
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3"),
            "the whole comparison was recomputed against the chosen parent"
        );
        for (index, parent) in parents.iter().enumerate() {
            assert_eq!(
                window.find(choice(parent)).checked(),
                Some(index == 1),
                "parent {} of 3 is marked {}",
                index + 1,
                if index == 1 { "current" } else { "not current" }
            );
        }
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "main side only"),
            "this parent lacks the file the main side kept"
        );
        assert!(visible_label(window, "docs branch only"));
        assert!(
            !visible_label(window, "side branch only"),
            "the side branch's file is this parent's own"
        );

        window.click(choice(&parents[2]), cx);
    })
    .expect("the second parent's comparison");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| {
                label
                    == format!(
                        "{} · third parent → {}",
                        short(&parents[2]),
                        short(&merged.merge)
                    )
            })
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(visible_label(window, "main side only"));
        assert!(
            visible_label(window, "side branch only"),
            "a parent keeps what it brought in"
        );
        assert!(
            !visible_label(window, "docs branch only"),
            "the docs branch's file belongs to this parent"
        );

        window.click(choice(&parents[0]), cx);
    })
    .expect("the third parent's comparison");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| {
                label
                    == format!(
                        "{} · first parent → {}",
                        short(&parents[0]),
                        short(&merged.merge)
                    )
            })
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(visible_label(window, "side branch only"));
        assert!(!visible_label(window, "main side only"));
    })
    .expect("the first parent's comparison");

    assert_eq!(fixture.head(), head_before, "HEAD is unchanged");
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
        "no object was written while choosing parents"
    );
}

#[gpui_kit::test]
fn the_parent_can_be_chosen_by_keyboard(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let parent_label = |index: usize| {
        let ordinal = ["first", "second", "third"][index];
        format!(
            "{} · {ordinal} parent → {}",
            short(&parents[index]),
            short(&merged.merge)
        )
    };
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == parent_label(0))
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-n", cx);
    })
    .expect("choose the next parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == parent_label(1))
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-n", cx);
    })
    .expect("choose the last parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == parent_label(2))
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-n", cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(parent_label(2).as_str())
        );
        window.press("secondary-p", cx);
    })
    .expect("the last parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == parent_label(1))
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &parents[1].to_string()
                ))
                .checked(),
            Some(true),
            "the keyboard choice is the comparison on screen"
        );

        window.click(
            history_identity::commit_row(&proofread_git_comparison(&merged.docs_side)),
            cx,
        );
    })
    .expect("the second parent");
    let single_parent_label = format!("{} → {}", short(&merged.root), short(&merged.docs_side));
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == single_parent_label)
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-n", cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(single_parent_label.as_str()),
            "a commit with one parent has nowhere else to compare from"
        );
    })
    .expect("the single-parent commit");
}

#[gpui_kit::test]
fn a_failed_parent_leaves_no_stale_comparison_and_one_click_recovers(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let choice = |parent: &git2::Oid| proofread::identity::parent_choice(&row, &parent.to_string());
    let label = |index: usize| {
        let ordinal = ["first", "second", "third"][index];
        format!(
            "{} · {ordinal} parent → {}",
            short(&parents[index]),
            short(&merged.merge)
        )
    };

    cx.update_window(handle, |_, window, cx| {
        window.click(choice(&parents[1]), cx);
    })
    .expect("choose the second parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| {
                label
                    == format!(
                        "{} · second parent → {}",
                        short(&parents[1]),
                        short(&merged.merge)
                    )
            })
    });

    let third_tree = fixture
        .repository
        .find_commit(parents[2])
        .expect("the third parent")
        .tree()
        .expect("its tree")
        .id();
    fixture.remove_loose_object(third_tree);
    cx.update_window(handle, |_, window, cx| {
        window.click(choice(&parents[2]), cx);
    })
    .expect("choose the unreadable parent");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-detail-error").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(format!("{} · not available", label(2)).as_str()),
            "the target names the parent that could not be read"
        );
        for (index, parent) in parents.iter().enumerate() {
            assert_eq!(
                window.find(choice(parent)).checked(),
                Some(false),
                "no parent is presented as the shown comparison (parent {})",
                index + 1
            );
        }
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            !visible_label(window, "main side only"),
            "the replaced comparison's bytes are not presented as the current one"
        );

        window.click(choice(&parents[1]), cx);
    })
    .expect("the failed parent");

    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| {
                label
                    == format!(
                        "{} · second parent → {}",
                        short(&parents[1]),
                        short(&merged.merge)
                    )
            })
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find(choice(&parents[1])).checked(),
            Some(true),
            "the recovered comparison's parent is the current one"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the failure is cleared by the readable comparison"
        );
        assert!(
            visible_label(window, "main side only"),
            "the recovered comparison shows its own bytes"
        );
    })
    .expect("the recovery");
}

#[gpui_kit::test]
fn parent_shortcuts_stay_out_of_the_repository_picker(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let second_label = format!(
        "{} · second parent → {}",
        short(&parents[1]),
        short(&merged.merge)
    );
    let third_label = format!(
        "{} · third parent → {}",
        short(&parents[2]),
        short(&merged.merge)
    );

    // Start on the middle parent, so neither direction can be masked by the
    // first/last clamp.
    cx.update_window(handle, |_, window, cx| {
        window.click(
            proofread::identity::parent_choice(&row, &parents[1].to_string()),
            cx,
        );
    })
    .expect("choose the second parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == second_label)
    });

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_some(),
            "the picker is open with its search field"
        );
        window.press("secondary-n", cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(second_label.as_str()),
            "the next-parent shortcut does not reach the workspace behind the picker"
        );
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &parents[1].to_string()
                ))
                .checked(),
            Some(true),
            "the comparison behind the picker is unchanged"
        );
        assert!(
            window.try_find("proofread-picker").is_some(),
            "the shortcut did not dismiss the picker"
        );

        window.press("secondary-p", cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(second_label.as_str()),
            "the previous-parent shortcut does not reach the workspace behind the picker"
        );
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &parents[1].to_string()
                ))
                .checked(),
            Some(true)
        );
    })
    .expect("the picker's keyboard ownership");

    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_none(),
            "Escape closes the picker"
        );
        window.press("secondary-n", cx);
    })
    .expect("the picker dismissed");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == third_label)
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &parents[2].to_string()
                ))
                .checked(),
            Some(true),
            "after dismissal the shortcut really selects the third parent"
        );
    })
    .expect("the restored keyboard path");
}

#[gpui_kit::test]
fn every_parent_choice_is_reachable_at_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let (fixture, merged) = wide_merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 7
    });
    let row = proofread_git_comparison(&merged.merge);
    let choice = |parent: &git2::Oid| proofread::identity::parent_choice(&row, &parent.to_string());
    let label = |index: usize| {
        let ordinal = ["first", "second", "third", "fourth", "fifth"][index];
        format!(
            "{} · {ordinal} parent → {}",
            short(&merged.parents[index]),
            short(&merged.merge)
        )
    };
    cx.update_window(handle, |_, window, cx| {
        window.click(history_identity::commit_row(&row), cx);
    })
    .expect("select the merge");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|target| target == label(0))
    });

    let minimum = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(
        minimum.height,
        px(33. * 20.),
        "the minimum window is 33 rem tall at the 20 px font"
    );
    assert_eq!(
        minimum.width,
        px(52. * 20.),
        "the minimum window is 52 rem wide at the 20 px font"
    );
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let pane = window.find("proofread-main-area").bounds();
        let row = window.find("proofread-parent-choices").bounds();
        let fifth = window.find(choice(&merged.parents[4])).bounds();
        assert!(
            row.left() >= pane.left() && row.right() <= pane.right(),
            "the choices row stays inside the detail pane: row={row:?} pane={pane:?}"
        );
        assert!(
            row.top() >= pane.top() && row.bottom() <= pane.bottom(),
            "the choices row stays on the band's own line: row={row:?} pane={pane:?}"
        );
        assert!(
            fifth.right() > row.right(),
            "the fifth choice starts beyond the row's viewport at this size: choice={fifth:?} row={row:?}"
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 1")
        );
        assert!(
            visible_label(window, "main side only"),
            "the first parent's comparison shows its own side of the file"
        );
    })
    .expect("the minimum zoomed window");

    let own_lines = [
        "side branch only",
        "docs branch only",
        "tests branch only",
        "bench branch only",
    ];
    for (offset, line) in own_lines.iter().enumerate() {
        let index = offset + 1;
        cx.update_window(handle, |_, window, cx| {
            window.press("secondary-n", cx);
        })
        .expect("choose the next parent");
        settle_until(cx, handle, |window, _| {
            window
                .try_find("proofread-comparison-target")
                .and_then(|element| element.label().map(str::to_owned))
                .is_some_and(|target| target == label(index))
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(choice(&merged.parents[index])).checked(),
                Some(true),
                "parent {} of 5 is the comparison shown",
                index + 1
            );
            assert!(
                visible_label(window, line),
                "parent {} of 5 shows its own change ({line})",
                index + 1
            );
        })
        .expect("the walked parent's comparison");
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let pane = window.find("proofread-main-area").bounds();
        let fifth = window.find(choice(&merged.parents[4])).bounds();
        assert!(
            fifth.top() >= pane.top() && fifth.bottom() <= pane.bottom(),
            "the last choice stays on the detail pane's band line: {fifth:?} pane={pane:?}"
        );
    })
    .expect("the fifth parent's choice");
}

/// Up past the top of the file that is read, which the heading lies above.
fn reveal_commit_header(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    for _ in 0..3 {
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), window.viewport_size().height)),
            cx,
        );
        window.render_frame(cx);
    }
}

#[gpui_kit::test]
fn clicking_the_parent_already_shown_keeps_the_selection_and_does_not_reload(
    cx: &mut TestAppContext,
) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let first_label = format!(
        "{} · first parent → {}",
        short(&merged.parents()[0]),
        short(&merged.merge)
    );
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|target| target == first_label)
    });

    cx.update_window(handle, |_, window, cx| {
        support::read_single_file(window, cx);
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "the second changed file is selected"
        );
    })
    .expect("navigate to the second file");

    cx.update_window(handle, |_, window, cx| {
        reveal_commit_header(window, cx);
        window.click(
            proofread::identity::parent_choice(&row, &merged.parents()[0].to_string()),
            cx,
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "the file the user was reading is still selected"
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(first_label.as_str())
        );
        assert!(
            window.try_find("proofread-comparison-loading").is_none(),
            "no comparison was started again"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "nothing failed"
        );
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &merged.parents()[0].to_string()
                ))
                .checked(),
            Some(true)
        );
    })
    .expect("the same parent again");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "nothing was reloaded after the click"
        );
    })
    .expect("the unchanged comparison");
}

#[gpui_kit::test]
fn an_unreadable_default_baseline_keeps_the_merge_and_its_real_choices(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let refs_before = fixture.refs();
    let head_before = fixture.head();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();
    let first_tree = fixture
        .repository
        .find_commit(merged.parents()[0])
        .expect("the first parent")
        .tree()
        .expect("its tree")
        .id();
    fixture.remove_loose_object(first_tree);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-detail-error").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        let error = window
            .find("proofread-detail-error")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            error.contains(&short(&merged.parents()[0])),
            "the failure names the parent that could not be read: {error}"
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Merge every side"),
            "the merge itself is still named"
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(
                format!(
                    "{} · first parent → {} · not available",
                    short(&merged.parents()[0]),
                    short(&merged.merge)
                )
                .as_str()
            )
        );
        for (index, parent) in merged.parents().iter().enumerate() {
            let choice = window.find(proofread::identity::parent_choice(
                &row,
                &parent.to_string(),
            ));
            assert_eq!(
                choice.checked(),
                Some(false),
                "parent {} is offered but not presented as shown",
                index + 1
            );
        }
    })
    .expect("the failed baseline's band");

    cx.update_window(handle, |_, window, cx| {
        window.click(
            proofread::identity::parent_choice(&row, &merged.parents()[1].to_string()),
            cx,
        );
    })
    .expect("choose the readable parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|target| {
                target
                    == format!(
                        "{} · second parent → {}",
                        short(&merged.parents()[1]),
                        short(&merged.merge)
                    )
            })
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "main side only"),
            "the chosen parent's own bytes are shown"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the readable comparison cleared the failure"
        );
    })
    .expect("the readable parent's comparison");

    assert_eq!(fixture.head(), head_before, "HEAD is unchanged");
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
}

#[gpui_kit::test]
fn a_commit_that_disappeared_reports_in_the_comparison_region(cx: &mut TestAppContext) {
    let (fixture, commits) = history_fixture();
    let Commits { root, .. } = commits;
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });

    fixture.remove_loose_object(root);
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&root)),
            cx,
        );
    })
    .expect("select the unreadable commit");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-detail-error").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let error = window
            .find("proofread-detail-error")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            error.contains("could not be read"),
            "the region says the commit could not be read: {error}"
        );
        assert!(
            window.try_find("proofread-detail-empty").is_none(),
            "the empty state does not hide the failure"
        );
        assert!(
            window.try_find("proofread-commit-metadata").is_none(),
            "a commit nobody could read has no band"
        );
    })
    .expect("the failure in the comparison region");
}

#[gpui_kit::test]
fn rapid_parent_changes_show_only_the_newest_comparison(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let first_label = format!(
        "{} · first parent → {}",
        short(&parents[0]),
        short(&merged.merge)
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(first_label.as_str()),
            "the merge's first parent is the comparison shown after selecting it"
        );
        let _ = cx;
    })
    .expect("the merge's own comparison");

    cx.update_window(handle, |_, window, cx| {
        window.click(
            proofread::identity::parent_choice(&row, &parents[2].to_string()),
            cx,
        );
        window.click(
            proofread::identity::parent_choice(&row, &parents[1].to_string()),
            cx,
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(
                format!(
                    "{} · second parent → {}",
                    short(&parents[1]),
                    short(&merged.merge)
                )
                .as_str()
            )
        );
    })
    .expect("rapid parent changes");

    let second_label = format!(
        "{} · second parent → {}",
        short(&parents[1]),
        short(&merged.merge)
    );
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == second_label)
    });
    // Let any abandoned read finish and be offered to the workspace.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(second_label.as_str()),
            "the abandoned third-parent read never replaced the current one"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "a superseded read is not reported as a failure"
        );
        assert!(
            visible_label(window, "docs branch only"),
            "the current parent's comparison is the one displayed"
        );
        assert!(
            !visible_label(window, "side branch only"),
            "the superseded parent's comparison never reached the screen"
        );
        assert_eq!(
            window
                .find(proofread::identity::parent_choice(
                    &row,
                    &parents[1].to_string()
                ))
                .checked(),
            Some(true)
        );
    })
    .expect("the newest comparison");
}

#[gpui_kit::test]
fn a_parent_that_cannot_be_read_is_reported_and_the_others_still_work(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();

    let third_tree = fixture
        .repository
        .find_commit(parents[2])
        .expect("the third parent")
        .tree()
        .expect("its tree")
        .id();
    fixture.remove_loose_object(third_tree);

    cx.update_window(handle, |_, window, cx| {
        window.click(
            proofread::identity::parent_choice(&row, &parents[2].to_string()),
            cx,
        );
    })
    .expect("choose the unreadable parent");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-detail-error").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let error = window
            .find("proofread-detail-error")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            error.contains("could not be read"),
            "the failure says the read failed: {error}"
        );
        assert!(
            error.contains(&short(&parents[2])),
            "the failure names the parent it could not compare with: {error}"
        );
        assert!(
            window.try_find("proofread-parent-choices").is_some(),
            "the parents the commit really has stay available after a failure"
        );

        window.click(
            proofread::identity::parent_choice(&row, &parents[1].to_string()),
            cx,
        );
    })
    .expect("the failure");
    let second_label = format!(
        "{} · second parent → {}",
        short(&parents[1]),
        short(&merged.merge)
    );
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == second_label)
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the recoverable failure is cleared by a readable comparison"
        );
        assert!(
            visible_label(window, "main side only"),
            "a readable parent works after the failure"
        );
    })
    .expect("the recovery");
}

#[gpui_kit::test]
fn opening_a_repository_lists_its_commits_and_shows_the_selected_commit(cx: &mut TestAppContext) {
    let (fixture, commits) = history_fixture();
    let Commits { second, head, .. } = commits;
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");

    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(
                fixture
                    .path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .as_ref()
            )
        );
        assert!(window.try_find("proofread-repository-notice").is_none());
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );

        assert!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &head
                )))
                .label()
                .is_some_and(|label| label
                    .starts_with(&format!("{} · Add the diff region", &head.to_string()[..7]))),
            "the row leads with its short id and subject"
        );
        assert!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &second
                )))
                .label()
                .is_some_and(|label| label.starts_with(&format!(
                    "{} · Split the workspace",
                    &second.to_string()[..7]
                ))),
            "the row leads with its short id and subject"
        );

        assert_eq!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &head
                )))
                .selected(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Add the diff region")
        );
        // The time is relative to now, which this test does not hold still; the
        // date it was authored on is in the name.
        let attribution = window
            .find("proofread-commit-attribution")
            .label()
            .map(str::to_owned)
            .unwrap_or_default();
        assert!(
            attribution.starts_with("Ada Lovelace · ")
                && attribution.ends_with(" ago · authored 2024-03-04 10:12"),
            "{attribution}"
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(format!("{} → {}", &second.to_string()[..7], &head.to_string()[..7]).as_str())
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 1")
        );

        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "pub fn render() -> &'static str {"),
            "the commit's added source is the reviewable content"
        );
    })
    .expect("render the Proofread window");
}

fn proofread_git_comparison(oid: &git2::Oid) -> proofread_review::ComparisonId {
    proofread_review::ComparisonId::new(format!("git/{oid}"))
}

#[gpui_kit::test]
fn the_root_commit_is_reviewed_against_the_empty_tree(cx: &mut TestAppContext) {
    let (fixture, _commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-column", cx);
        window.press("end", cx);
    })
    .expect("select the root commit");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.starts_with("Empty tree → "))
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Open the workspace")
        );
        assert!(
            window
                .find("proofread-comparison-target")
                .label()
                .is_some_and(|label| label.starts_with("Empty tree → ")),
            "a root commit's baseline is named"
        );
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "members = [\"crates/proofread\"]"),
            "the root commit's whole content is the reviewable source"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_path_that_is_not_a_repository_is_reported_and_the_workspace_still_works(
    cx: &mut TestAppContext,
) {
    let directory = TempDir::new().expect("a temporary directory");
    let typed = directory.path().display().to_string();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        open_repository(window, cx, directory.path());
    })
    .expect("open the repository picker");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-repository-problem").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        let problem = window.find("proofread-repository-problem");
        assert_eq!(problem.role(), Some(Role::Alert));
        let label = problem.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("does not look like a Git repository"),
            "the picker says what failed: {label}"
        );
        assert_eq!(
            label.matches(&typed).count(),
            1,
            "the failure names the path the user chose, once: {label}"
        );
        assert_eq!(
            support::picker_input(window).and_then(|input| input.value().map(str::to_owned)),
            Some(typed.clone())
        );
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert!(window.try_find("proofread-repository-unusable").is_none());

        window.input("/", cx);
    })
    .expect("render the Proofread window");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-repository-problem").is_none()
    });
}

#[gpui_kit::test]
fn an_unborn_repository_says_it_has_no_commits_yet(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-shift-o", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window)
                .expect("picker query")
                .visible(),
            "the open command's path field is shown"
        );
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        assert_eq!(
            support::picker_input(window).expect("picker query").value(),
            Some(fixture.path().to_string_lossy().as_ref()),
            "the path field holds the repository path that was typed"
        );
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-repository-unborn").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let message = window.find("proofread-repository-unborn");
        let label = message.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("has no commits yet"),
            "an empty repository is an answer, not a failure: {label}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("unborn main")
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn rapid_selection_shows_only_the_current_commit(cx: &mut TestAppContext) {
    let (fixture, commits) = history_fixture();
    let Commits { root, .. } = commits;
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });

    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&root)),
            cx,
        );
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&commits.second)),
            cx,
        );
    })
    .expect("rapid selection");

    settle_until(cx, handle, |window, _| {
        window.find("proofread-file-indicator").label().is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &commits.second
                )))
                .selected(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Split the workspace")
        );
        assert!(
            visible_label(window, "pub const HISTORY_MIN_WIDTH: f32 = 15.0;"),
            "the current commit's content is shown"
        );
        assert!(
            !visible_label(window, "members = [\"crates/proofread\"]"),
            "the abandoned selection's content is not shown"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn reviewing_a_repository_changes_no_ref_head_index_or_working_file(cx: &mut TestAppContext) {
    let (fixture, _commits) = history_fixture();
    let refs_before = fixture.refs();
    let index_before = fixture.index_bytes();
    let worktree_before = fixture.worktree_bytes();
    let empty_tree_before = fixture.has_empty_tree_object();
    let head_before = fixture.head();
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-column", cx);
        window.press("end", cx);
    })
    .expect("select the root commit");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-file-indicator").label().is_some()
    });

    assert_eq!(fixture.head(), head_before, "HEAD is unchanged");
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
        "reviewing a root commit wrote no object"
    );
}

#[gpui_kit::test]
fn history_is_read_a_page_at_a_time_as_the_list_is_scrolled(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    for index in 0..55 {
        fixture.commit(
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));
    let root = fixture
        .repository
        .revparse_single("HEAD~54")
        .expect("the root commit")
        .id();
    cx.update_window(handle, |_, window, _| {
        let rendered = window.find_all_by_role(Role::ListItem).len();
        assert!(
            rendered < proofread_git::HISTORY_PAGE_SIZE,
            "the first page is read in full but only its visible rows are built: {rendered}"
        );
        assert!(
            window
                .try_find(history_identity::commit_row(&proofread_git_comparison(
                    &root
                )))
                .is_none(),
            "a commit below the viewport is not rendered"
        );
        assert!(
            window.try_find("proofread-history-more").is_none(),
            "no control has to be pressed to read on"
        );
    })
    .expect("the bounded first page");

    scroll_history_until(cx, handle, 200., "the root commit", |window| {
        window
            .try_find(history_identity::commit_row(&proofread_git_comparison(
                &root,
            )))
            .is_some_and(|row| row.visible())
    });
    cx.update_window(handle, |_, window, _| {
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &root,
        )));
        assert!(
            row.label().is_some_and(
                |label| label.starts_with(&format!("{} · Commit 0", &root.to_string()[..7]))
            ),
            "the row leads with its short id and subject"
        );
    })
    .expect("the whole history");
}

#[gpui_kit::test]
fn the_list_is_as_long_as_the_history_and_a_jump_reads_through_to_it(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    for index in 0..175 {
        fixture.commit(
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));
    let root = fixture
        .repository
        .revparse_single("HEAD~174")
        .expect("the root commit")
        .id();

    cx.update_window(handle, |_, window, cx| {
        window.scroll(
            "proofread-list-column",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-100_000.))),
            cx,
        );
    })
    .expect("scroll to the end of the list");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(history_identity::commit_row(&proofread_git_comparison(
                &root,
            )))
            .is_some_and(|row| row.visible())
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &root
                )))
                .label()
                .is_some_and(|label| label.contains("root commit")),
            "the root's graph was carried down through every page above it"
        );
        assert!(
            window.try_find(history_identity::unread_row(174)).is_none(),
            "a row whose commit was read is that commit's row"
        );
    })
    .expect("the end of the history");
}

fn first_page_shown(window: &Window, fixture: &Fixture) -> bool {
    window
        .try_find(history_identity::commit_row(&proofread_git_comparison(
            &fixture.head(),
        )))
        .is_some()
}

/// Scroll the commit list a little at a time until `done` holds, or fail. A
/// positive `step` scrolls towards older commits.
fn scroll_history_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    step: f32,
    what: &str,
    mut done: impl FnMut(&Window) -> bool,
) {
    for _ in 0..200 {
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("look at the commit list");
        if reached {
            return;
        }
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "proofread-list-column",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-step))),
                cx,
            );
        })
        .expect("scroll the commit list");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("scrolling the commit list never reached {what}");
}

#[gpui_kit::test]
fn the_arrows_still_move_after_the_row_menu_closes_and_its_row_scrolls_away(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    for index in 0..55 {
        fixture.commit(
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));
    let head = history_identity::commit_row(&proofread_git_comparison(&fixture.head()));
    cx.update_window(handle, |_, window, cx| window.click(head.clone(), cx))
        .expect("select the newest commit");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Commit 54")
    });
    for _ in 0..200 {
        let open = cx
            .update_window(handle, |_, window, cx| {
                window.press("enter", cx);
                window.render_frame(cx);
                window.render_frame(cx);
                window.try_find("proofread-review-preset/commit").is_some()
            })
            .expect("open the row's menu");
        if open {
            break;
        }
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close a menu opened too early");
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-review-preset/commit").is_none());
    })
    .expect("close the row's menu");
    scroll_history_until(cx, handle, 200., "the selected row out of view", |window| {
        window
            .try_find(head.clone())
            .is_none_or(|row| !row.visible())
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.press("down", cx);
    })
    .expect("move the selection");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Commit 53")
    });
}

#[gpui_kit::test]
fn a_corrupt_head_is_reported_and_the_workspace_recovers(cx: &mut TestAppContext) {
    let (fixture, _commits) = history_fixture();
    std::fs::write(fixture.repository.path().join("HEAD"), "not a ref\n")
        .expect("corrupt the fixture HEAD");
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-repository-problem").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let problem = window.find("proofread-repository-problem");
        let label = problem.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("HEAD") && label.contains(&fixture.path().display().to_string()),
            "an unreadable HEAD is a failure of the named folder, not an empty history: {label}"
        );
        assert_eq!(problem.role(), Some(Role::Alert));
        window.press("escape", cx);
        window.press("escape", cx);
        window.render_frame(cx);
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_large_file_is_summarised_with_its_real_size_not_shown_as_empty(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let big = format!("{}\n", "y".repeat(600 * 1024));
    fixture.write_text("big.txt", &big);
    fixture.stage_all();
    fixture.commit_staged("Add a large note");
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-no-text-diff/big.txt").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-unsupported-artifacts").is_none());
        let reason = window
            .find("proofread-no-text-diff/big.txt")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            reason.contains("too large to load")
                && reason.contains(&format!(
                    "modified application/octet-stream ({} bytes), content not loaded",
                    big.len()
                )),
            "the file is summarised with its media type and real size: {reason}"
        );
        assert!(
            window.try_find("proofread-comparison-empty").is_none(),
            "a large file is never presented as an empty comparison"
        );
    })
    .expect("render the Proofread window");
}

fn assert_metadata_lines_are_readable(window: &gpui_kit::Window, context: &str) {
    let pane = window.find("proofread-main-area").bounds();
    let one_line = window.find("proofread-commit-subject").bounds().size.height;
    assert!(
        one_line >= px(10.),
        "{context}: the subject line has a text line's height: {one_line:?}"
    );
    for id in [
        "proofread-commit-attribution",
        "proofread-comparison-target",
    ] {
        let line = window.find(id).bounds();
        assert!(
            line.size.height >= px(10.),
            "{context}: {id} keeps its line: {line:?} (subject {one_line:?})"
        );
        assert!(
            line.top() >= pane.top() && line.bottom() <= pane.bottom(),
            "{context}: {id} lies inside the detail pane: {line:?} pane={pane:?}"
        );
    }
    let region = window.find("proofread-comparison-region").bounds();
    assert!(
        region.size.height >= window.rem_size() * 8.,
        "{context}: the comparison keeps its floor beside the metadata: {region:?}"
    );
}

#[gpui_kit::test]
fn metadata_lines_stay_readable_for_normal_and_root_commits(cx: &mut TestAppContext) {
    let (fixture, commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });

    cx.update_window(handle, |_, window, _| {
        assert_metadata_lines_are_readable(window, "normal commit");
    })
    .expect("the newest commit's metadata");

    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&commits.root)),
            cx,
        );
    })
    .expect("select the root commit");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.starts_with("Empty tree → "))
    });
    cx.update_window(handle, |_, window, _| {
        assert_metadata_lines_are_readable(window, "root commit");
    })
    .expect("the root commit's metadata");

    cx.simulate_window_resize(handle, gpui_kit::size(px(1400.), px(1000.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_metadata_lines_are_readable(window, "root commit at 1400x1000");
    })
    .expect("the resized window");

    cx.update_window(handle, |_, window, cx| {
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.font_size = px(20.);
        });
        window.render_frame(cx);
        assert_metadata_lines_are_readable(window, "root commit at 20px rem");
    })
    .expect("the zoomed window");
}

/// A repository whose history has two branches, a merge, and one cached
/// remote-tracking ref, all at distinct author times so the row order is a
/// fact rather than a tie.
struct GraphFixture {
    fixture: Fixture,
    root: git2::Oid,
    topic: git2::Oid,
    released: git2::Oid,
    merge: git2::Oid,
}

fn graph_fixture() -> GraphFixture {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at(
        "HEAD",
        "Open the workspace",
        &[("app.txt", "one\n")],
        1_709_543_520,
    );
    let main = fixture.commit_on_at(
        "HEAD",
        "Add the graph",
        &[("app.txt", "two\n")],
        1_709_543_580,
    );
    fixture.branch_at("refs/heads/topic", root);
    let topic = fixture.commit_on_at(
        "refs/heads/topic",
        "Try a lane",
        &[("lane.txt", "topic\n")],
        1_709_543_640,
    );
    fixture.branch_at("refs/remotes/origin/release", root);
    let released = fixture.commit_on_at(
        "refs/remotes/origin/release",
        "Cached release",
        &[("release.txt", "released\n")],
        1_709_543_700,
    );
    let merge = fixture.merge_on(
        "refs/heads/main",
        main,
        topic,
        "Merge the lane",
        1_709_543_760,
    );
    support::match_files_to_head(&fixture.repository);
    GraphFixture {
        fixture,
        root,
        topic,
        released,
        merge,
    }
}

#[gpui_kit::test]
fn the_graph_shows_merges_branches_and_cached_remote_refs(cx: &mut TestAppContext) {
    let GraphFixture {
        fixture,
        root,
        topic,
        released,
        merge,
        ..
    } = graph_fixture();
    let refs_before = fixture.refs();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });

    cx.update_window(handle, |_, window, _| {
        for oid in [merge, released] {
            let id = proofread_git_comparison(&oid);
            let row = window.find(history_identity::commit_row(&id)).bounds();
            let cell = window.find(history_identity::graph_cell(&id)).bounds();
            assert_eq!((cell.top(), cell.bottom()), (row.top(), row.bottom()));
        }
        assert_eq!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &merge
                )))
                .label(),
            Some("Graph: lane 1 of 2 · 2 parents")
        );
        assert_eq!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &released
                )))
                .label(),
            Some("Graph: lane 3 of 3 · 1 parent")
        );
        assert_eq!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &root
                )))
                .label(),
            Some("Graph: lane 1 of 3 · root commit · continues")
        );

        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &proofread_git_comparison(&merge),
                    "refs/heads/main"
                ))
                .label(),
            Some("main · checked out")
        );
        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &proofread_git_comparison(&topic),
                    "refs/heads/topic"
                ))
                .label(),
            Some("topic")
        );
        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &proofread_git_comparison(&released),
                    "refs/remotes/origin/release"
                ))
                .label(),
            Some("origin/release")
        );
    })
    .expect("the graph rows");

    assert_eq!(
        fixture.refs(),
        refs_before,
        "reading the graph changed no ref"
    );
    assert!(
        fixture
            .repository
            .find_reference("refs/heads/origin/release")
            .is_err(),
        "a cached remote ref never becomes a local branch"
    );
}

#[gpui_kit::test]
fn ref_tip_navigation_distinguishes_the_inspected_ref_from_the_checked_out_branch(
    cx: &mut TestAppContext,
) {
    let GraphFixture { fixture, merge, .. } = graph_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &merge
                )))
                .selected(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert!(
            support::no_ref_marked(window),
            "selecting the checked-out branch inspects no other ref"
        );
    })
    .expect("the checked-out branch's tip");

    cx.update_window(handle, |_, window, cx| {
        // The selected row, not the middle of the column: whichever row is
        // there would be selected instead.
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&merge)),
            cx,
        );
        window.press("secondary-down", cx);
    })
    .expect("inspect the next ref tip");
    settle_until(cx, handle, |window, _| !support::no_ref_marked(window));
    cx.update_window(handle, |_, window, _| {
        assert!(support::is_inspecting(window, "refs/heads/topic"));
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the branch actually checked out is still named as its own fact"
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Try a lane"),
            "the inspected ref's own tip commit is shown"
        );
    })
    .expect("the inspected local branch");

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-down", cx);
    })
    .expect("inspect the next ref tip");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Cached release")
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::is_inspecting(window, "refs/remotes/origin/release"),
            "a cached remote-tracking ref is inspectable and named as one"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
    })
    .expect("the inspected remote-tracking ref");

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-up", cx);
    })
    .expect("inspect the previous ref tip");
    settle_until(cx, handle, |window, _| {
        support::is_inspecting(window, "refs/heads/topic")
    });
}

#[gpui_kit::test]
fn a_sidebar_row_whose_tip_is_past_the_loaded_pages_is_reached_by_paging(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Root", &[("log.txt", "0\n")], 1_709_543_520);
    fixture.branch_at("refs/heads/legacy", root);
    for index in 1..60u32 {
        fixture.commit_on_at(
            "HEAD",
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
            1_709_543_520 + i64::from(index) * 60,
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        first_page_shown(window, &fixture)
            && window
                .try_find("proofread-sidebar-ref/refs/heads/legacy")
                .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-ref/refs/heads/legacy", cx);
    })
    .expect("choose the branch");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Root")
    });
    cx.update_window(handle, |_, window, _| {
        assert!(support::is_inspecting(window, "refs/heads/legacy"));
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &root,
        )));
        assert_eq!(row.selected(), Some(true));
        assert!(row.visible(), "the tip is scrolled into view: {row:?}");
    })
    .expect("the revealed tip");
}

#[gpui_kit::test]
fn paging_continues_the_graph_and_reaches_a_cached_remote_tip(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Root", &[("log.txt", "0\n")], 1_709_543_520);
    // A cached remote-tracking ref that only the second page of history reaches.
    fixture.branch_at("refs/remotes/origin/legacy", root);
    for index in 1..60u32 {
        fixture.commit_on_at(
            "HEAD",
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
            1_709_543_520 + i64::from(index) * 60,
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));

    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find(history_identity::commit_row(&proofread_git_comparison(
                    &root
                )))
                .is_none(),
            "the oldest commit is not rendered before its page is read"
        );
    })
    .expect("the bounded first page");

    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&fixture.head())),
            cx,
        );
        window.press("secondary-down", cx);
    })
    .expect("inspect the cached remote tip");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Root")
    });
    cx.update_window(handle, |_, window, _| {
        assert!(support::is_inspecting(window, "refs/remotes/origin/legacy"));
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &root,
        )));
        assert_eq!(row.selected(), Some(true));
        assert!(
            row.visible(),
            "the selected row is scrolled into view: {row:?}"
        );
        assert_eq!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &root
                )))
                .label(),
            Some("Graph: lane 1 of 1 · root commit · continues")
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Root"),
            "the selected commit's own metadata is shown"
        );
        assert!(
            window
                .try_find("proofread-comparison-target")
                .and_then(|element| element.label().map(str::to_owned))
                .is_some_and(|label| label.starts_with("Empty tree → ")),
            "the root commit is compared with the empty tree, as before"
        );
    })
    .expect("the revealed cached remote tip");
}

#[gpui_kit::test]
fn a_long_history_renders_only_the_rows_in_view(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    for index in 0..120u32 {
        fixture.commit_on_at(
            "HEAD",
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
            1_709_543_520 + i64::from(index) * 60,
        );
    }
    let page_end = fixture
        .repository
        .revparse_single("HEAD~49")
        .expect("the page's oldest commit")
        .id();
    let oldest = fixture
        .repository
        .revparse_single("HEAD~119")
        .expect("the oldest commit")
        .id();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));

    cx.update_window(handle, |_, window, _| {
        let rendered = window.find_all_by_role(Role::ListItem).len();
        assert!(
            rendered < proofread_git::HISTORY_PAGE_SIZE,
            "only the rows in view are built ({rendered} of a full page)"
        );
        for oid in [&page_end, &oldest] {
            assert!(
                window
                    .try_find(history_identity::commit_row(&proofread_git_comparison(oid)))
                    .is_none(),
                "a row below the viewport is not rendered"
            );
        }
    })
    .expect("the virtualized page");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-column", cx);
        window.press("end", cx);
    })
    .expect("select the last commit of the page");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(history_identity::commit_row(&proofread_git_comparison(
                &page_end,
            )))
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &page_end,
        )));
        assert!(
            row.label()
                .is_some_and(|label| label
                    .starts_with(&format!("{} · Commit 70", &page_end.to_string()[..7]))),
            "the row leads with its short id and subject"
        );
        assert_eq!(row.selected(), Some(true));
        assert!(row.visible(), "the selected row is revealed, not just set");
        assert_eq!(
            window
                .find(history_identity::graph_cell(&proofread_git_comparison(
                    &page_end
                )))
                .label(),
            Some("Graph: lane 1 of 1 · 1 parent · continues")
        );
    })
    .expect("the revealed row");
}

/// A clone's usual shape: the checked-out branch and its cached remote-tracking
/// ref name the same commit.
fn clone_shaped_fixture() -> Fixture {
    let fixture = Fixture::empty();
    fixture.commit_on_at(
        "HEAD",
        "Open the workspace",
        &[("app.txt", "one\n")],
        1_709_543_520,
    );
    let head = fixture.commit_on_at(
        "HEAD",
        "Add the graph",
        &[("app.txt", "two\n")],
        1_709_543_580,
    );
    fixture.branch_at("refs/remotes/origin/main", head);
    fixture
}

#[gpui_kit::test]
fn a_remote_ref_at_the_checked_out_commit_is_not_inspected_on_open(cx: &mut TestAppContext) {
    let fixture = clone_shaped_fixture();
    let head = fixture.head();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 2
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &proofread_git_comparison(&head),
                    "refs/heads/main"
                ))
                .label(),
            Some("main · checked out · also origin/main")
        );
        assert!(
            window
                .try_find(history_identity::ref_chip(
                    &proofread_git_comparison(&head),
                    "refs/remotes/origin/main"
                ))
                .is_none(),
            "a branch and its remote twin are one pill"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert!(
            support::no_ref_marked(window),
            "an ordinary open inspects no reference"
        );

        window.click("proofread-list-column", cx);
        window.press("secondary-down", cx);
        window.render_frame(cx);
        assert!(
            support::no_ref_marked(window),
            "stepping onto the checked-out branch's tip inspects nothing"
        );
    })
    .expect("the clone-shaped repository");
}

fn assert_subject_spine(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    commits: &[git2::Oid],
    context: &str,
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let spines: Vec<gpui_kit::Pixels> = commits
            .iter()
            .map(|oid| {
                window
                    .find(history_identity::row_subject(&proofread_git_comparison(
                        oid,
                    )))
                    .bounds()
                    .left()
            })
            .collect();
        let first = spines[0];
        for (oid, spine) in commits.iter().zip(&spines) {
            assert!(
                (*spine - first).abs() <= px(0.5),
                "{context}: commit {} starts at {spine:?}, not {first:?} (all: {spines:?})",
                &oid.to_string()[..7]
            );
        }
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn history_rows_share_one_subject_spine_for_every_lane_count(cx: &mut TestAppContext) {
    let GraphFixture {
        fixture,
        root,
        topic,
        released,
        merge,
    } = graph_fixture();
    let commits = [merge, topic, released, root];
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    assert_subject_spine(cx, handle, &commits, "default window");

    cx.simulate_window_resize(handle, gpui_kit::size(px(1400.), px(1000.)));
    assert_subject_spine(cx, handle, &commits, "1400x1000");
    cx.update_window(handle, |_, window, cx| {
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.font_size = px(20.);
        });
        window.render_frame(cx);
    })
    .expect("zoom the window");
    assert_subject_spine(cx, handle, &commits, "20px rem");
}

#[gpui_kit::test]
fn an_orphaned_head_still_shows_the_history_its_other_refs_reach(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Root", &[("log.txt", "0\n")], 1_709_543_520);
    let newest = fixture.commit_on_at("HEAD", "Newest", &[("log.txt", "1\n")], 1_709_543_580);
    fixture.branch_at("refs/remotes/origin/main", newest);
    // Orphan the checkout: `HEAD` names a branch nothing created.
    std::fs::write(
        fixture.repository.path().join("HEAD"),
        "ref: refs/heads/deleted-branch\n",
    )
    .expect("point the fixture HEAD at a branch that does not exist");
    let refs_before = fixture.refs();
    let head_before = std::fs::read(fixture.repository.path().join("HEAD")).expect("HEAD bytes");
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 2
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-repository-unborn").is_none(),
            "an orphaned HEAD does not hide the repository's history"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("unborn deleted-branch"),
            "the checkout's own state is still stated"
        );
        assert!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &newest
                )))
                .label()
                .is_some_and(
                    |label| label.starts_with(&format!("{} · Newest", &newest.to_string()[..7]))
                ),
            "the row leads with its short id and subject"
        );
        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &proofread_git_comparison(&newest),
                    "refs/heads/main"
                ))
                .label(),
            Some("main · also origin/main")
        );
        assert!(
            window
                .try_find(history_identity::commit_row(&proofread_git_comparison(
                    &root
                )))
                .is_some(),
            "the reachable root commit is listed too"
        );
    })
    .expect("the orphaned checkout");
    assert_eq!(fixture.refs(), refs_before, "reading created no ref");
    assert_eq!(
        std::fs::read(fixture.repository.path().join("HEAD")).expect("HEAD bytes"),
        head_before,
        "`HEAD` is unchanged"
    );
}

#[gpui_kit::test]
fn a_queued_ref_reveal_never_overrides_a_newer_choice(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Root", &[("log.txt", "0\n")], 1_709_543_520);
    fixture.branch_at("refs/remotes/origin/legacy", root);
    for index in 1..60u32 {
        fixture.commit_on_at(
            "HEAD",
            &format!("Commit {index}"),
            &[("log.txt", &format!("{index}\n"))],
            1_709_543_520 + i64::from(index) * 60,
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| first_page_shown(window, &fixture));

    let newest = fixture.head();
    let chosen = fixture
        .repository
        .revparse_single("HEAD~3")
        .expect("a visible commit")
        .id();
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&newest)),
            cx,
        );
        window.press("secondary-down", cx);
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&chosen)),
            cx,
        );
    })
    .expect("choose a commit after queuing a reveal");

    // The page the reveal asked for does arrive: the whole history is read, so
    // scrolling reaches the root. The wheel moves no selection, so waiting on
    // it keeps this test from touching the selection it is about to assert.
    scroll_history_until(cx, handle, 200., "the root commit", |window| {
        window
            .try_find(history_identity::commit_row(&proofread_git_comparison(
                &root,
            )))
            .is_some()
    });
    scroll_history_until(cx, handle, -200., "the chosen commit", |window| {
        window
            .try_find(history_identity::commit_row(&proofread_git_comparison(
                &chosen,
            )))
            .is_some()
    });

    cx.update_window(handle, |_, window, _| {
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &chosen,
        )));
        assert_eq!(
            row.selected(),
            Some(true),
            "the reviewer's later choice stays selected"
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Commit 56"),
            "the later choice is what the detail region shows"
        );
        assert!(
            support::no_ref_marked(window),
            "the abandoned reveal inspects no reference"
        );
    })
    .expect("the later choice");
}

fn open_and_settle(cx: &mut TestAppContext, fixture: &Fixture, files: usize) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window
            .find("proofread-file-indicator")
            .label()
            .is_some_and(|label| label == format!("File 1 of {files}"))
    });
    handle
}

/// Highlighted once by the frame, so a second render is not needed to observe
/// the settled comparison.
fn render_settled(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn an_added_and_a_deleted_file_keep_their_missing_side_explicit(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit("Open the workspace", &[("gone.txt", "removed later\n")]);
    fixture.remove("gone.txt");
    fixture.commit("Replace the note", &[("new.txt", "added now\n")]);
    let handle = open_and_settle(cx, &fixture, 2);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert!(
            visible_label(window, "removed later"),
            "a deleted file still shows the content its original side had"
        );
        assert!(
            window.try_find(("new", 0usize)).is_none(),
            "a deleted file has no modified side to present"
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );

        support::next_file(window, cx);
    })
    .expect("render the Proofread window");
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 2")
        );
        assert!(
            visible_label(window, "added now"),
            "an added file shows the content its modified side has"
        );
        assert!(
            window.try_find(("old", 0usize)).is_none(),
            "an added file has no original side to present"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_pure_rename_is_presented_as_a_rename_instead_of_an_empty_change(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit("Open the workspace", &[("notes.txt", "alpha\nbeta\n")]);
    fixture.remove("notes.txt");
    fixture.commit("Rename the notes", &[("journal.txt", "alpha\nbeta\n")]);
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let said = support::file_header_says(window, "journal.txt");
        assert!(
            said.contains("notes.txt → journal.txt") && said.contains("Renamed, no content change"),
            "the moved file names both paths and states the content is unchanged: {said}"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the rename patch is a diff the component parses, not a failure"
        );
        assert!(
            window.find("file-header").visible(),
            "the component draws the renamed file"
        );
        assert!(
            window.try_find("proofread-comparison-empty").is_none(),
            "a rename is not an empty comparison"
        );
    })
    .expect("render the Proofread window");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_mode_only_change_states_the_old_and_new_mode(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit("Open the workspace", &[("tool.sh", "#!/bin/sh\necho hi\n")]);
    fixture.make_executable("tool.sh");
    fixture.commit("Make the tool executable", &[]);
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let said = support::file_header_says(window, "tool.sh");
        assert!(
            said.contains("mode 100644 → 100755") && said.contains("content unchanged"),
            "both modes are named instead of the file looking unchanged: {said}"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_binary_change_is_summarised_with_its_media_instead_of_looking_empty(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit_bytes(
        "Add the image",
        &[("image.bin", &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x01])],
    );
    fixture.commit_bytes(
        "Rewrite the image",
        &[("image.bin", &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x03])],
    );
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-unsupported-artifacts").is_none());
        let summary = window
            .find("proofread-no-text-diff/image.bin")
            .label()
            .unwrap_or_default()
            .to_owned();
        for expected in [
            "binary file",
            "no text diff",
            "application/octet-stream",
            "6 bytes",
        ] {
            assert!(
                summary.contains(expected),
                "the summary names `{expected}`: {summary}"
            );
        }
        assert!(
            !summary.contains("git/blob"),
            "Git's storage schema is not something to read: {summary}"
        );
        assert!(
            !summary.contains("content not loaded"),
            "a small binary is carried as approved bytes, not described as unloaded: {summary}"
        );
        assert_eq!(
            support::change_indicator(window),
            None,
            "there is no changed line to count"
        );
        assert!(
            window.try_find("proofread-comparison-empty").is_none(),
            "a binary change is not an empty comparison"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_text_change_is_navigable_and_copyable_through_the_diff_component(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[("notes.txt", "alpha\nbeta\ngamma\n")],
    );
    fixture.commit("Revise the note", &[("notes.txt", "alpha\nBETA\ngamma\n")]);
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 1")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );
        assert!(
            visible_label(window, "BETA") && visible_label(window, "beta"),
            "both sides of the changed line are the repository's real content"
        );

        window.within(("old", 1usize)).click(("line", 1usize), cx);
    })
    .expect("select a source line");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-a", cx);
        window.press("secondary-c", cx);
    })
    .expect("copy the selected source");

    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .expect("the copied source text");
    assert_eq!(
        copied.trim_end_matches('\n'),
        "alpha\nbeta\ngamma",
        "copying the original side yields the file the parent recorded"
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_raw_path_rename_states_both_paths_instead_of_looking_unchanged(cx: &mut TestAppContext) {
    // macOS refuses a file name that is not UTF-8.
    if cfg!(target_os = "macos") {
        return;
    }
    let fixture = Fixture::empty();
    fixture.write_raw(b"records/x\xfe.record", b"moved bytes\n");
    fixture.commit_bytes("Open the workspace", &[]);
    fixture.remove_raw(b"records/x\xfe.record");
    fixture.write_raw(b"records/x\xfd.record", b"moved bytes\n");
    fixture.commit_bytes("Move one raw record", &[]);
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let said = support::file_header_says(window, "records/x\\375.record");
        assert!(
            said.contains("records/x\\376.record → records/x\\375.record")
                && said.contains("Renamed, no content change"),
            "both raw paths are named, so the rename does not look like no change: {said}"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the escaped paths are a patch the Diff component parses"
        );
        assert!(
            window.find("file-header").visible(),
            "the component draws the renamed file"
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 1")
        );
        assert!(
            window.try_find("proofread-comparison-empty").is_none(),
            "a rename is a change, not an empty comparison"
        );
    })
    .expect("render the Proofread window");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_file_name_with_a_quote_does_not_break_the_comparison(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.commit(
        "Open the workspace",
        &[("note\"", "before\n"), ("other.txt", "kept\n")],
    );
    fixture.commit("Revise the quoted note", &[("note\"", "after\n")]);
    let handle = open_and_settle(cx, &fixture, 1);
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the quoted path parses, so no other file is lost either"
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 1")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );
        assert!(
            visible_label(window, "before") && visible_label(window, "after"),
            "both sides of the really named file are shown"
        );
    })
    .expect("render the Proofread window");
}

struct Positioned {
    root: git2::Oid,
    head: git2::Oid,
}

/// A repository whose newest commit changes three files, one of them in two
/// separate places.
fn positioned_fixture() -> (Fixture, Positioned) {
    let fixture = Fixture::empty();
    let mut lines = String::new();
    for line in 1..=40 {
        lines.push_str(&format!("line {line}\n"));
    }
    let root = fixture.commit(
        "Open the workspace",
        &[
            ("docs/notes.txt", "alpha\nbeta\n"),
            ("src/lib.rs", lines.as_str()),
        ],
    );
    // Two changes far apart, so the diff carries two separate changed groups.
    let mut revised = String::new();
    for line in 1..=40 {
        match line {
            2 => revised.push_str("line two, revised\n"),
            30 => revised.push_str("line thirty, revised\n"),
            _ => revised.push_str(&format!("line {line}\n")),
        }
    }
    let head = fixture.commit(
        "Revise the note and the library",
        &[
            ("docs/notes.txt", "alpha\nBETA\n"),
            ("src/lib.rs", revised.as_str()),
            ("src/new.rs", "pub fn added() {}\n"),
        ],
    );
    (fixture, Positioned { root, head })
}

fn file_and_change(window: &gpui_kit::Window) -> (Option<String>, Option<String>) {
    let label = |id: &'static str| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_owned))
    };
    (
        label("proofread-file-indicator"),
        support::change_indicator(window),
    )
}

#[gpui_kit::test]
fn a_comparison_is_revisited_at_the_file_and_change_it_was_left_on(cx: &mut TestAppContext) {
    let (fixture, positioned) = positioned_fixture();
    let handle = open_and_settle(cx, &fixture, 3);
    render_settled(cx, handle);
    let head = proofread_git_comparison(&positioned.head);
    let root = proofread_git_comparison(&positioned.root);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        assert_eq!(
            file_and_change(window),
            (
                Some("File 2 of 3".to_owned()),
                Some("Change 1 of 2".to_owned())
            ),
            "the second file of the newest commit has two changed groups"
        );
        window.press("n", cx);
    })
    .expect("navigate within the newest commit");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            file_and_change(window),
            (
                Some("File 2 of 3".to_owned()),
                Some("Change 2 of 2".to_owned())
            )
        );
    })
    .expect("the newest commit's position");

    cx.update_window(handle, |_, window, cx| {
        window.click(history_identity::commit_row(&root), cx);
    })
    .expect("select the older commit");
    settle_until(cx, handle, |window, _| {
        file_and_change(window).0.as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
    })
    .expect("navigate within the older commit");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(file_and_change(window).0.as_deref(), Some("File 2 of 2"));
    })
    .expect("the older commit's position");

    cx.update_window(handle, |_, window, cx| {
        window.click(history_identity::commit_row(&head), cx);
    })
    .expect("return to the newest commit");
    settle_until(cx, handle, |window, _| {
        file_and_change(window).0.as_deref() == Some("File 2 of 3")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            file_and_change(window),
            (
                Some("File 2 of 3".to_owned()),
                Some("Change 2 of 2".to_owned())
            ),
            "the file and the change the reviewer left are both restored"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "a remembered position is navigation, not a failure"
        );

        window.click(history_identity::commit_row(&head), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-comparison-loading").is_none(),
            "re-selecting the shown commit does not reload it"
        );
        assert_eq!(
            file_and_change(window),
            (
                Some("File 2 of 3".to_owned()),
                Some("Change 2 of 2".to_owned())
            ),
            "the same commit again keeps the reviewer's place"
        );
        assert!(
            window.try_find("proofread-detail-error").is_none(),
            "the same commit again shows nothing else"
        );
    })
    .expect("the same commit again");

    cx.update_window(handle, |_, window, cx| {
        window.click(history_identity::commit_row(&root), cx);
    })
    .expect("back to the older commit");
    settle_until(cx, handle, |window, _| {
        file_and_change(window).0.as_deref() == Some("File 2 of 2")
    });
}

#[gpui_kit::test]
fn each_parent_comparison_of_one_commit_keeps_its_own_place(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });
    let row = proofread_git_comparison(&merged.merge);
    let parents = merged.parents();
    let choice = |parent: &git2::Oid| proofread::identity::parent_choice(&row, &parent.to_string());
    let target = |parent: &git2::Oid| {
        format!(
            "{} · first parent → {}",
            short(parent),
            short(&merged.merge)
        )
    };
    let second_target = format!(
        "{} · second parent → {}",
        short(&parents[1]),
        short(&merged.merge)
    );
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == target(&parents[0]))
    });

    cx.update_window(handle, |_, window, cx| {
        support::read_single_file(window, cx);
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        assert_eq!(file_and_change(window).0.as_deref(), Some("File 2 of 3"));
    })
    .expect("navigate within the commit's own comparison");
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        reveal_commit_header(window, cx);
        window.click(choice(&parents[1]), cx);
    })
    .expect("choose the second parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == second_target)
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            file_and_change(window).0.as_deref(),
            Some("File 1 of 3"),
            "another baseline is another comparison, so nothing is inherited"
        );
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        window.press("]", cx);
    })
    .expect("navigate within the second parent's comparison");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(file_and_change(window).0.as_deref(), Some("File 3 of 3"));
    })
    .expect("the second parent's position");

    cx.update_window(handle, |_, window, cx| {
        reveal_commit_header(window, cx);
        window.click(choice(&parents[0]), cx);
    })
    .expect("choose the first parent again");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == target(&parents[0]))
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            file_and_change(window).0.as_deref(),
            Some("File 2 of 3"),
            "the commit's own comparison keeps its own place"
        );
        reveal_commit_header(window, cx);
        window.click(choice(&parents[1]), cx);
    })
    .expect("back to the second parent");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label == second_target)
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            file_and_change(window).0.as_deref(),
            Some("File 3 of 3"),
            "the other baseline keeps its own place too"
        );
    })
    .expect("the second parent's restored position");
}

#[gpui_kit::test]
fn leaving_the_review_forgets_the_places_it_remembered(cx: &mut TestAppContext) {
    let (fixture, positioned) = positioned_fixture();
    let handle = open_and_settle(cx, &fixture, 3);
    render_settled(cx, handle);
    let head = proofread_git_comparison(&positioned.head);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
    })
    .expect("navigate within the newest commit");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(file_and_change(window).0.as_deref(), Some("File 2 of 3"));
    })
    .expect("the newest commit's position");

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        support::run_command(window, cx, "Source:");
    })
    .expect("leave for the sample and return to the repository");
    settle_until(cx, handle, |window, _| {
        file_and_change(window).0.as_deref() == Some("File 1 of 3")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find(history_identity::commit_row(&head)).selected(),
            Some(true),
            "the repository reopens at the commit its history starts from"
        );
        assert_eq!(
            file_and_change(window).0.as_deref(),
            Some("File 1 of 3"),
            "the place read in the review that was left is not applied here"
        );
    })
    .expect("the repository's fresh review");
}

/// The moment the row tests hold still, so a relative time is a fact of the
/// fixture and not of the day the suite runs.
const NOW: i64 = 1_800_000_000;

/// Commits of known age, oldest first, each `ago` seconds before [`NOW`].
fn aged_fixture(ages: &[i64]) -> (Fixture, Vec<git2::Oid>) {
    let fixture = Fixture::empty();
    let commits = ages
        .iter()
        .enumerate()
        .map(|(index, ago)| {
            fixture.commit_on_at(
                "HEAD",
                &format!("Change {index}"),
                &[("log.txt", &format!("{index}\n"))],
                NOW - ago,
            )
        })
        .collect();
    (fixture, commits)
}

fn open_at_now(cx: &mut TestAppContext, fixture: &Fixture, rows: usize) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update(|cx| cx.set_global(proofread_clock::Clock::fixed(NOW)));
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == rows
    });
    handle
}

#[gpui_kit::test]
fn a_commit_row_reads_its_author_and_age_on_a_second_line(cx: &mut TestAppContext) {
    // Newest last: 45 days, 3 days, 2 hours, 5 minutes, and 10 seconds old.
    let (fixture, commits) = aged_fixture(&[45 * 86_400, 3 * 86_400, 7_200, 300, 10]);
    let handle = open_at_now(cx, &fixture, 5);
    let expected = [
        "just now",
        "5 minutes ago",
        "2 hours ago",
        "3 days ago",
        "1 month ago",
    ];
    // The counts are read after the rows are drawn.
    let last = history_identity::row_meta(&proofread_git_comparison(&commits[0]));
    settle_until(cx, handle, |window, _| {
        window
            .try_find(last.clone())
            .and_then(|meta| meta.label().map(|label| label.ends_with("1 file")))
            == Some(true)
    });
    cx.update_window(handle, |_, window, _| {
        for (oid, age) in commits.iter().rev().zip(expected) {
            let id = proofread_git_comparison(oid);
            assert_eq!(
                window.find(history_identity::row_meta(&id)).label(),
                Some(format!("Ada Lovelace · {age} · 1 file").as_str()),
            );
        }
    })
    .expect("the rows' second lines");
}

#[gpui_kit::test]
fn a_commit_rows_full_id_and_date_are_in_its_name_without_opening_it(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    let handle = open_at_now(cx, &fixture, 2);
    let older = commits[0].to_string();
    cx.update_window(handle, |_, window, _| {
        let row = window.find(history_identity::commit_row(&proofread_git_comparison(
            &commits[0],
        )));
        let name = row.label().expect("the row has an accessible name");
        assert!(name.contains(&older), "the whole id is named: {name}");
        assert!(
            name.contains("authored 2027-01-15 08:55"),
            "the full date is named: {name}"
        );
        assert!(
            name.starts_with(&format!("{} · Change 0", &older[..7])),
            "the short id and subject still lead: {name}"
        );
    })
    .expect("the older row");
}

#[gpui_kit::test]
fn a_long_reference_name_is_cut_and_never_pushes_the_rest_off_the_row(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    let long = "feature/an-extraordinarily-long-branch-name-that-keeps-going-and-going";
    fixture.branch_at(&format!("refs/heads/{long}"), commits[1]);
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, _| {
        let id = proofread_git_comparison(&commits[1]);
        let row = window.find(history_identity::commit_row(&id)).bounds();
        let meta = window.find(history_identity::row_meta(&id)).bounds();
        let chip = window
            .find(history_identity::ref_chip(
                &id,
                &format!("refs/heads/{long}"),
            ))
            .bounds();
        assert_eq!(
            window
                .find(history_identity::ref_chip(
                    &id,
                    &format!("refs/heads/{long}")
                ))
                .label(),
            Some(long),
            "the whole name stays available to a reader of the interface"
        );
        assert!(
            chip.size.width < row.size.width / 2.,
            "the name is cut: {chip:?} in {row:?}"
        );
        assert!(
            meta.size.width >= proofread_theme::at_base(104.).to_pixels(window.rem_size()),
            "the author and age keep room: {meta:?}"
        );
        assert!(
            meta.right() <= row.right() && chip.right() <= row.right(),
            "nothing leaves the row: chip {chip:?} meta {meta:?} row {row:?}"
        );
        assert!(
            (chip.center().y - meta.center().y).abs() < px(2.),
            "names share the author's line: chip {chip:?} meta {meta:?}"
        );
    })
    .expect("the newest row");
}

#[gpui_kit::test]
fn a_tag_is_named_as_a_tag_and_the_checked_out_branch_says_so(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    fixture.branch_at("refs/tags/v1.0", commits[1]);
    fixture.branch_at("refs/heads/topic", commits[0]);
    fixture.branch_at("refs/remotes/upstream/elsewhere", commits[0]);
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, _| {
        let older = proofread_git_comparison(&commits[0]);
        let newer = proofread_git_comparison(&commits[1]);
        let label = |id: &proofread_review::ComparisonId, name: &str| {
            window
                .find(history_identity::ref_chip(id, name))
                .label()
                .map(str::to_owned)
        };
        assert_eq!(
            label(&newer, "refs/tags/v1.0").as_deref(),
            Some("tag v1.0"),
            "one tag is a pill of its own, named as a tag"
        );
        assert_eq!(
            label(&older, "refs/heads/topic").as_deref(),
            Some("topic"),
            "a branch that is not checked out is its name"
        );
        assert_eq!(
            label(&older, "refs/remotes/upstream/elsewhere").as_deref(),
            Some("upstream/elsewhere"),
            "a remote branch with no local twin is a pill of its own"
        );
        assert_eq!(
            label(&newer, "refs/heads/main").as_deref(),
            Some("main · checked out"),
            "the branch the checkout stands on is named as such"
        );
        let row = window.find(history_identity::commit_row(&older)).bounds();
        let meta = window.find(history_identity::row_meta(&older)).bounds();
        let branch = window
            .find(history_identity::ref_chip(&older, "refs/heads/topic"))
            .bounds();
        assert!(
            (branch.center().y - meta.center().y).abs() < px(2.),
            "names share the author's line: {branch:?} {meta:?}"
        );
        assert!(
            branch.left() >= meta.right() && branch.right() <= row.right(),
            "the names follow the author and age, inside the row: \
             {branch:?} {meta:?} {row:?}"
        );
    })
    .expect("the rows");
}

#[gpui_kit::test]
fn many_tags_on_one_commit_are_one_pill_with_their_count(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    for unit in 0..43 {
        fixture.branch_at(&format!("refs/tags/unit-{unit:02}/v0.2.0"), commits[1]);
    }
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, _| {
        let id = proofread_git_comparison(&commits[1]);
        let pill = window.find(history_identity::ref_chip(&id, "refs/tags/"));
        let name = pill.label().expect("the tag pill has a name").to_owned();
        assert!(
            name.starts_with("43 tags: unit-00/v0.2.0, unit-01/v0.2.0"),
            "the pill names how many tags and which: {name}"
        );
        assert!(
            window
                .try_find(history_identity::ref_chip(&id, "refs/tags/unit-00/v0.2.0"))
                .is_none(),
            "no tag is a pill of its own beside the count"
        );
        let checked_out = window
            .find(history_identity::ref_chip(&id, "refs/heads/main"))
            .bounds();
        let tags = pill.bounds();
        assert!(
            tags.left() >= checked_out.right(),
            "the checkout's pill comes first and nothing is drawn over it: \
             {checked_out:?} {tags:?}"
        );
        assert!(
            checked_out.size.width >= window.rem_size() * 3.,
            "the checkout's pill keeps its name: {checked_out:?}"
        );
    })
    .expect("the tagged row");
}

#[gpui_kit::test]
fn past_two_pills_a_row_collapses_the_rest_into_one_count(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    fixture.branch_at("refs/heads/alpha", commits[1]);
    fixture.branch_at("refs/heads/beta", commits[1]);
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, _| {
        let id = proofread_git_comparison(&commits[1]);
        let pills: Vec<_> = ["refs/heads/main", "refs/heads/alpha", "refs/heads/beta"]
            .into_iter()
            .filter(|name| {
                window
                    .try_find(history_identity::ref_chip(&id, name))
                    .is_some()
            })
            .collect();
        assert_eq!(
            pills,
            ["refs/heads/main", "refs/heads/alpha"],
            "the checkout's pill and one more are drawn; the third is not a pill of its own"
        );
        let more = window.find(history_identity::ref_overflow(&id));
        let name = more.label().expect("the count has a name").to_owned();
        assert_eq!(name, "1 more: beta", "the count names what it holds");
        let alpha = window
            .find(history_identity::ref_chip(&id, "refs/heads/alpha"))
            .bounds();
        assert!(
            more.bounds().left() >= alpha.right(),
            "the count follows the pills: {alpha:?} {:?}",
            more.bounds()
        );
    })
    .expect("the row with three branches");
}

fn own_background(window: &Window, target: Bounds<Pixels>) -> Background {
    let scale = window.scale_factor();
    let want = [target.left(), target.top(), target.right(), target.bottom()].map(f32::from);
    window
        .painted_quads()
        .iter()
        .rev()
        .find_map(|quad| {
            let outer = [
                quad.bounds.left().0 / scale,
                quad.bounds.top().0 / scale,
                quad.bounds.right().0 / scale,
                quad.bounds.bottom().0 / scale,
            ];
            (0..4)
                .all(|side| (outer[side] - want[side]).abs() <= 1.)
                .then_some(quad.background)
        })
        .unwrap_or_else(|| panic!("nothing fills {target:?}"))
}

#[gpui_kit::test]
fn each_pill_is_painted_in_its_own_ref_colour(cx: &mut TestAppContext) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    let (alpha, beta, delta) = ("refs/heads/alpha", "refs/heads/beta", "refs/heads/delta");
    for name in [alpha, beta, delta] {
        fixture.branch_at(name, commits[0]);
    }
    assert_ne!(ref_colour(alpha), ref_colour(beta), "two colours");
    assert_ne!(ref_colour(beta), ref_colour(delta), "two colours");
    assert_ne!(ref_colour(alpha), ref_colour(delta), "two colours");
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, cx| {
        let id = proofread_git_comparison(&commits[0]);
        let look = proofread_theme::look(cx);
        let tint = |name: &str| {
            Background::from(
                look.lane(ref_colour(name))
                    .opacity(proofread_theme::REF_TINT),
            )
        };
        let fill = |name: &str| {
            own_background(
                window,
                window.find(history_identity::ref_chip(&id, name)).bounds(),
            )
        };
        for name in [alpha, beta] {
            assert_eq!(
                fill(name),
                tint(name),
                "{name} is tinted with its own branch"
            );
        }
        let count = own_background(
            window,
            window.find(history_identity::ref_overflow(&id)).bounds(),
        );
        assert_eq!(
            count,
            tint(delta),
            "the count is tinted as the first pill it stands for"
        );
    })
    .expect("the row with three branches");
}

#[gpui_kit::test]
fn the_commit_header_copies_the_full_id(cx: &mut TestAppContext) {
    let (fixture, commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 3
    });
    let full = commits.head.to_string();
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Add the diff region")
        );
        assert_eq!(
            window.find("proofread-commit-id").label(),
            Some(&full[..7]),
            "the header names the short id"
        );
        let copy = window.find("proofread-commit-copy");
        assert_eq!(copy.label(), Some("Copy the commit id"));
        window.click("proofread-commit-copy", cx);
        window.render_frame(cx);
    })
    .expect("copy the id");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(full),
        "the whole id is copied, not the short one"
    );
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&commits.second)),
            cx,
        );
    })
    .expect("select another commit");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Split the workspace")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-commit-copy", cx);
        window.render_frame(cx);
    })
    .expect("copy the other commit's id");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(commits.second.to_string()),
        "the other commit's button copies its own id while the first one's mark still stands"
    );
}

fn totals_of(window: &gpui_kit::Window) -> Option<String> {
    window
        .try_find("proofread-commit-totals")
        .and_then(|bar| bar.label().map(str::to_owned))
}

#[gpui_kit::test]
fn the_bar_under_the_header_counts_the_files_and_the_lines_added_and_removed(
    cx: &mut TestAppContext,
) {
    let (fixture, commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| totals_of(window).is_some());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            totals_of(window).as_deref(),
            Some("1 file changed, 3 lines added, 0 lines removed")
        );
    })
    .expect("the newest commit's bar");

    for (commit, totals) in [
        (
            &commits.second,
            "2 files changed, 3 lines added, 1 line removed",
        ),
        (
            &commits.root,
            "2 files changed, 4 lines added, 0 lines removed",
        ),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.click(
                history_identity::commit_row(&proofread_git_comparison(commit)),
                cx,
            );
        })
        .expect("select a commit");
        settle_until(cx, handle, |window, _| {
            totals_of(window).as_deref() == Some(totals)
        });
    }
}

#[gpui_kit::test]
fn while_a_repository_is_read_the_history_says_what_it_is_waiting_for(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    let mut said: Vec<String> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let listed = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                for id in [
                    "proofread-repository-opening",
                    "proofread-repository-loading",
                ] {
                    if let Some(message) = window.try_find(id) {
                        let text = message.label().unwrap_or_default().to_owned();
                        if said.last() != Some(&text) {
                            said.push(text);
                        }
                    }
                }
                window.find_all_by_role(Role::ListItem).len() == 3
            })
            .expect("render the window");
        if listed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the commits never arrived"
        );
        cx.executor().tick();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !said.is_empty()
            && said.iter().all(|text| {
                text.starts_with("Opening ") || text == "Reading this repository's history…"
            }),
        "the wait is said in words: {said:?}"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-repository-opening").is_none()
                && window.try_find("proofread-repository-loading").is_none(),
            "nothing waits once the commits are listed"
        );
    })
    .expect("the settled history");
}

mod stacked {
    use super::*;

    fn header_shown(window: &gpui_kit::Window, path: &str) -> bool {
        !window
            .find_all_by_label(&format!("Collapse {path}"))
            .is_empty()
    }

    fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    fn file_rows(window: &gpui_kit::Window) -> Vec<String> {
        window
            .find_all_by_role(Role::ListItem)
            .iter()
            .filter(|row| row.visible())
            .filter_map(|row| row.label().map(str::to_owned))
            .filter(|label| label.starts_with("Modified: ") || label.starts_with("Added: "))
            .collect()
    }

    #[gpui_kit::test]
    fn a_commits_files_are_listed_in_place_of_the_commits_until_a_branch_is_revealed(
        cx: &mut TestAppContext,
    ) {
        let (fixture, _) = positioned_fixture();
        let handle = open_and_settle(cx, &fixture, 3);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(file_rows(window), Vec::<String>::new());
            support::open_list_tab(window, cx, 1);
            assert_eq!(
                window.find("proofread-list-column").label(),
                Some("Files"),
                "the region is named after the list in it"
            );
            let rows = file_rows(window);
            assert_eq!(rows.len(), 3, "{rows:?}");
            let library = window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .find(|row| {
                    row.label()
                        .is_some_and(|label| label.contains("src/lib.rs"))
                })
                .expect("the library's row");
            use gpui_kit::test::*;
            let center = library.bounds().center();
            window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        })
        .expect("list the commit's files");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(file_and_change(window).0.as_deref(), Some("File 2 of 3"));
            window.press("down", cx);
        })
        .expect("choose a file");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 3 of 3"),
                "the arrows walk the files, as they do in a review"
            );
            support::show_sidebar(window, cx);
            window.render_frame(cx);
            window.click("proofread-sidebar-ref/refs/heads/main", cx);
        })
        .expect("reveal a branch");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-list-column").label(),
                Some("Commits"),
                "a branch is revealed in the history"
            );
            assert_eq!(file_rows(window), Vec::<String>::new());
        })
        .expect("the commits again");
    }

    #[gpui_kit::test]
    fn a_commit_is_read_in_one_scroll_or_one_file_at_a_time(cx: &mut TestAppContext) {
        let (fixture, _) = positioned_fixture();
        let handle = open_and_settle(cx, &fixture, 3);
        cx.simulate_window_resize(handle, gpui_kit::size(px(1366.), px(1400.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-files-view-continuous")
                    && support::is_chosen(window, "proofread-diff-layout-unified"),
                "a commit starts in one scroll, unified, as a review does"
            );
            for path in ["docs/notes.txt", "src/lib.rs", "src/new.rs"] {
                assert!(header_shown(window, path), "{path} is in the one scroll");
            }
        })
        .expect("the one scroll");

        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx);
        })
        .expect("choose one file at a time");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(support::is_chosen(window, "proofread-files-view-single"));
            assert!(header_shown(window, "docs/notes.txt"), "the selected file");
            assert!(
                !header_shown(window, "src/lib.rs") && !header_shown(window, "src/new.rs"),
                "no other file is on screen"
            );
        })
        .expect("one file");

        cx.update_window(handle, |_, window, cx| {
            support::next_file(window, cx);
        })
        .expect("the next file");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(file_and_change(window).0.as_deref(), Some("File 2 of 3"));
            assert!(header_shown(window, "src/lib.rs"));
            assert!(!header_shown(window, "docs/notes.txt"));
        })
        .expect("the second file alone");
    }

    #[gpui_kit::test]
    fn in_a_narrow_window_the_commit_list_stays_reachable_and_the_commits_files_stay_readable(
        cx: &mut TestAppContext,
    ) {
        let (fixture, _) = positioned_fixture();
        let handle = open_and_settle(cx, &fixture, 3);
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for base_font in [15., 20.] {
            cx.update(|cx| {
                gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(base_font))
            });
            let minimum = cx.update(|cx| proofread::min_window_size(cx));
            cx.simulate_window_resize(handle, minimum);
            settle_frames(cx, handle);
            cx.update_window(handle, |_, window, _| {
                let viewport = window.viewport_size();
                let rem = window.rem_size();
                let list = window.find("proofread-list-column").bounds();
                let main = window.find("proofread-main-area").bounds();
                assert!(
                    list.size.width >= proofread::HISTORY_MIN_WIDTH.to_pixels(rem) - px(1.),
                    "at {base_font}px the commit list keeps its column: {list:?}"
                );
                assert!(
                    main.size.width >= proofread::DETAIL_MIN_WIDTH.to_pixels(rem) - px(1.)
                        && main.right() <= viewport.width + px(1.)
                        && list.right() <= main.left() + px(1.),
                    "at {base_font}px the files have a column of their own: {main:?} in {viewport:?}"
                );
                let rows: Vec<_> = window
                    .find_all_by_role(Role::ListItem)
                    .into_iter()
                    .filter(|row| row.visible() && row.label().is_some_and(|l| l.contains("commit ")))
                    .collect();
                assert!(rows.len() >= 2, "both commits are listed: {}", rows.len());
                for row in &rows {
                    assert!(
                        row.bounds().left() >= list.left() - px(1.)
                            && row.bounds().right() <= list.right() + px(1.),
                        "a commit row is not clipped by its column: {:?} in {list:?}",
                        row.bounds()
                    );
                }
                for id in ["proofread-commit-metadata", "diff-body"] {
                    let bounds = window.find(id).bounds();
                    assert!(
                        bounds.left() >= main.left() - px(1.)
                            && bounds.right() <= main.right() + px(1.)
                            && bounds.bottom() <= viewport.height + px(1.),
                        "at {base_font}px {id} lies inside the main area: {bounds:?} in {main:?}"
                    );
                }
            })
            .expect("measure the repository view");
            cx.update_window(handle, |_, window, cx| {
                use gpui_kit::test::TestEventExt as _;
                let older = window
                    .find_all_by_role(Role::ListItem)
                    .into_iter()
                    .find(|row| {
                        row.visible()
                            && row
                                .label()
                                .is_some_and(|l| l.contains("Open the workspace"))
                    })
                    .expect("the older commit's row");
                let center = older.bounds().center();
                window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
                window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
                window.render_frame(cx);
            })
            .expect("choose the older commit");
            settle_frames(cx, handle);
            cx.update_window(handle, |_, window, _| {
                assert!(
                    header_shown(window, "docs/notes.txt"),
                    "its file is readable"
                );
                assert!(!header_shown(window, "src/new.rs"), "and only its files");
                let body = window.find("diff-body").bounds();
                assert!(
                    body.size.width >= px(10.) * window.rem_size().as_f32() / 15.
                        && body.size.height >= px(60.),
                    "the diff keeps room to read: {body:?}"
                );
            })
            .expect("the older commit's files");
            cx.update_window(handle, |_, window, cx| {
                window.press("up", cx);
                window.render_frame(cx);
            })
            .expect("back to the newest commit");
            settle_frames(cx, handle);
        }
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = default_font)
        });
    }

    fn tall_commit(files: usize) -> Fixture {
        let fixture = Fixture::empty();
        let body = |edited: bool| -> String {
            (1..=60)
                .map(|line| match (edited, line) {
                    (true, 5) | (true, 50) => format!("line {line}, revised\n"),
                    _ => format!("line {line}\n"),
                })
                .collect()
        };
        let before: Vec<(String, String)> = (0..files)
            .map(|index| (format!("src/file{index:03}.rs"), body(false)))
            .collect();
        let before: Vec<(&str, &str)> = before
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        fixture.commit("Add the files", &before);
        let after: Vec<(String, String)> = (0..files)
            .map(|index| (format!("src/file{index:03}.rs"), body(true)))
            .collect();
        let after: Vec<(&str, &str)> = after
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        fixture.commit("Revise the files", &after);
        fixture
    }

    fn wheel(cx: &mut TestAppContext, handle: AnyWindowHandle, pixels: f32) {
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-pixels))),
                cx,
            );
        })
        .expect("scroll the diff");
        settle_frames(cx, handle);
    }

    fn press_in_diff(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press a key");
        settle_frames(cx, handle);
    }

    fn position(cx: &mut TestAppContext, handle: AnyWindowHandle) -> (String, String) {
        cx.update_window(handle, |_, window, _| {
            let (file, change) = file_and_change(window);
            (file.unwrap_or_default(), change.unwrap_or_default())
        })
        .expect("the position")
    }

    #[gpui_kit::test]
    fn the_two_switches_are_keys_and_the_choices_are_the_reviewers_in_a_review_too(
        cx: &mut TestAppContext,
    ) {
        let (fixture, positioned) = positioned_fixture();
        fixture.branch_at("refs/heads/topic", positioned.head);
        fixture.branch_at("refs/heads/base", positioned.root);
        let handle = open_and_settle(cx, &fixture, 3);
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-main-area", cx);
            window.press("o", cx);
            window.press("v", cx);
            window.render_frame(cx);
            assert!(
                support::is_chosen(window, "proofread-files-view-single")
                    && support::is_chosen(window, "proofread-diff-layout-split"),
                "`o` and `v` choose one file at a time and a split diff on a commit"
            );
            support::choose_reading(window, cx, "proofread-files-view-continuous");
            support::choose_reading(window, cx, "proofread-diff-layout-unified");
            window.render_frame(cx);
            assert!(
                support::is_chosen(window, "proofread-files-view-continuous")
                    && support::is_chosen(window, "proofread-diff-layout-unified"),
                "the pointer chooses them back"
            );
            support::choose_reading(window, cx, "proofread-files-view-single");
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
        })
        .expect("choose on a commit");

        cx.update_window(handle, |_, window, cx| {
            support::start_comparison(window, cx);
            window.render_frame(cx);
        })
        .expect("start a comparison");
        settle_until(cx, handle, |window, _| {
            window
                .try_find("proofread-branch-target/refs/heads/base")
                .is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-branch-target/refs/heads/base", cx);
        })
        .expect("choose the target");
        settle_until(cx, handle, |window, _| {
            window
                .try_find("proofread-branch-feature/refs/heads/topic")
                .is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-branch-feature/refs/heads/topic", cx);
        })
        .expect("choose the feature");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-branch-title").is_some()
                && window.try_find("proofread-review-controls").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-files-view-single")
                    && support::is_chosen(window, "proofread-diff-layout-split"),
                "the review is read the way the commit was"
            );
        })
        .expect("the review's switches");
    }

    #[gpui_kit::test]
    fn the_keys_go_through_the_changes_and_files_and_the_position_follows_the_scroll(
        cx: &mut TestAppContext,
    ) {
        let fixture = tall_commit(8);
        let handle = open_and_settle(cx, &fixture, 8);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-main-area", cx)
        })
        .expect("focus the diff");
        assert_eq!(
            position(cx, handle),
            ("File 1 of 8".into(), "Change 1 of 2".into())
        );
        press_in_diff(cx, handle, "n");
        assert_eq!(
            position(cx, handle),
            ("File 1 of 8".into(), "Change 2 of 2".into())
        );
        press_in_diff(cx, handle, "n");
        assert_eq!(
            position(cx, handle),
            ("File 2 of 8".into(), "Change 1 of 2".into()),
            "`n` goes on into the next file"
        );
        press_in_diff(cx, handle, "p");
        assert_eq!(
            position(cx, handle),
            ("File 1 of 8".into(), "Change 2 of 2".into())
        );
        press_in_diff(cx, handle, "]");
        press_in_diff(cx, handle, "]");
        assert_eq!(position(cx, handle).0, "File 3 of 8");
        press_in_diff(cx, handle, "[");
        assert_eq!(position(cx, handle).0, "File 2 of 8");
        cx.update_window(handle, |_, window, _| {
            let body = window.find("diff-body").bounds();
            let header = window
                .find_all_by_label("Collapse src/file001.rs")
                .first()
                .expect("the file's header")
                .bounds()
                .top();
            assert!(
                (header - body.top()).abs() < px(16.),
                "`[` brings the file to the top of the scroll"
            );
        })
        .expect("the file at the top");

        wheel(cx, handle, 1_500.);
        let (file, _) = position(cx, handle);
        assert_ne!(file, "File 2 of 8", "the indicator follows the wheel");
        let after_wheel: usize = file
            .trim_start_matches("File ")
            .split(' ')
            .next()
            .and_then(|number| number.parse().ok())
            .expect("a file number");
        assert!(after_wheel > 2);
        press_in_diff(cx, handle, "]");
        assert_eq!(
            position(cx, handle).0,
            format!("File {} of 8", after_wheel + 1),
            "the next file is the one after where the scroll is"
        );
    }

    #[gpui_kit::test]
    fn a_commit_has_no_coverage_findings_or_threads_and_the_review_keys_do_nothing(
        cx: &mut TestAppContext,
    ) {
        let (fixture, _) = positioned_fixture();
        let handle = open_and_settle(cx, &fixture, 3);
        cx.simulate_window_resize(handle, gpui_kit::size(px(1366.), px(1400.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            for path in ["docs/notes.txt", "src/lib.rs", "src/new.rs"] {
                assert!(header_shown(window, path));
                assert!(
                    window
                        .try_find(format!("proofread-file-reviewed/{path}"))
                        .is_none()
                        && window
                            .try_find(format!("proofread-file-mark/{path}"))
                            .is_none(),
                    "{path} has no Reviewed control"
                );
            }
            assert!(
                window.find_all_by_label("Finding").is_empty()
                    && window.try_find("proofread-findings-tab").is_none()
                    && window.try_find("proofread-file-findings").is_none(),
                "no Finding button, no draft"
            );
            let inputs = window.find_all_by_role(Role::TextInput).len();
            let reviewed = window.find_all_by_label("Reviewed by you").len();
            window.click("proofread-main-area", cx);
            for key in ["r", "u", "c", "shift-c", "e", "f", "up", "down"] {
                window.press(key, cx);
                window.render_frame(cx);
            }
            assert_eq!(
                window.find_all_by_role(Role::TextInput).len(),
                inputs,
                "no composer opened"
            );
            assert!(
                window.try_find("proofread-picker").is_none()
                    && window.try_find("proofread-composer").is_none(),
                "no dialog or composer opened"
            );
            assert!(
                window.try_find("proofread-finding-notice").is_none(),
                "`f` on a commit does nothing, and says nothing"
            );
            assert_eq!(
                window.find_all_by_label("Reviewed by you").len(),
                reviewed,
                "nothing was marked"
            );
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 1 of 3"),
                "`r` did not go on to the next file"
            );
        })
        .expect("press the review keys on a commit");

        cx.update_window(handle, |_, window, cx| {
            for (query, id) in [
                ("reviewed", "mark-reviewed"),
                ("reviewed", "unreview"),
                ("finding on the selected", "write-line-finding"),
                ("finding on the file", "write-file-finding"),
                ("edit the finding", "edit-finding"),
            ] {
                let label = support::command_label(window, cx, query, id)
                    .unwrap_or_else(|| panic!("{id} is listed, unavailable"));
                assert!(
                    label.contains("Open a branch review") || label.contains("Findings belong"),
                    "{id} says why: {label}"
                );
            }
        })
        .expect("the palette's reasons");
    }

    #[gpui_kit::test]
    fn a_merges_stacked_files_and_totals_follow_the_parent_chosen(cx: &mut TestAppContext) {
        let (fixture, merged) = merge_fixture();
        let handle = open_and_settle(cx, &fixture, 3);
        cx.simulate_window_resize(handle, gpui_kit::size(px(1366.), px(1400.)));
        settle_frames(cx, handle);
        let row = proofread_git_comparison(&merged.merge);
        cx.update_window(handle, |_, window, _| {
            for path in ["side.txt", "docs.txt", "resolution.txt"] {
                assert!(
                    header_shown(window, path),
                    "{path} against the first parent"
                );
            }
            assert!(!header_shown(window, "main.txt"));
            assert_eq!(
                totals_of(window).as_deref(),
                Some("3 files changed, 3 lines added, 0 lines removed")
            );
        })
        .expect("the first parent's stack");

        cx.update_window(handle, |_, window, cx| {
            window.click(
                proofread::identity::parent_choice(&row, &merged.side_side.to_string()),
                cx,
            );
        })
        .expect("choose the second parent");
        settle_until(cx, handle, |window, _| {
            header_shown(window, "main.txt") && !header_shown(window, "side.txt")
        });
        cx.update_window(handle, |_, window, _| {
            for path in ["main.txt", "docs.txt", "resolution.txt"] {
                assert!(
                    header_shown(window, path),
                    "{path} against the second parent"
                );
            }
            assert_eq!(
                totals_of(window).as_deref(),
                Some("3 files changed, 3 lines added, 0 lines removed")
            );
        })
        .expect("the second parent's stack");

        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx);
            window.click(
                proofread::identity::parent_choice(&row, &merged.docs_side.to_string()),
                cx,
            );
        })
        .expect("one file of the third parent");
        settle_until(cx, handle, |window, _| {
            header_shown(window, "main.txt") && !header_shown(window, "docs.txt")
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                !header_shown(window, "side.txt") && !header_shown(window, "resolution.txt"),
                "one file of the third parent's three"
            );
        })
        .expect("the third parent's first file");
    }

    fn pick_file(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.press("secondary-g", cx);
            window.render_frame(cx);
        })
        .expect("open the picker");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.input(name, cx);
            window.render_frame(cx);
        })
        .expect("type the name");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .expect("choose the file");
        settle_frames(cx, handle);
    }

    #[gpui_kit::test]
    fn a_commit_of_300_files_scrolls_to_its_end_and_any_file_can_be_chosen(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::empty();
        let files: Vec<(String, String)> = (0..300)
            .map(|index| {
                (
                    format!("many/file{index:03}.txt"),
                    "one\ntwo\nthree\n".to_owned(),
                )
            })
            .collect();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        fixture.commit("Add the files", &files);
        let handle = open_and_settle(cx, &fixture, 300);
        settle_frames(cx, handle);

        pick_file(cx, handle, "file299");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 300 of 300")
            );
            let body = window.find("diff-body").bounds();
            let header = window
                .find_all_by_label("Collapse many/file299.txt")
                .first()
                .expect("the last file's header")
                .bounds()
                .top();
            assert!(
                (header - body.top()).abs() < px(16.),
                "the last of 300 files is at the top: {header:?} in {body:?}"
            );
        })
        .expect("the last file");
        pick_file(cx, handle, "file150");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 151 of 300")
            );
            assert!(header_shown(window, "many/file150.txt"));
        })
        .expect("a file from the middle");
        wheel(cx, handle, -400_000.);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 1 of 300"),
                "the wheel goes back to the top"
            );
        })
        .expect("the top");

        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx)
        })
        .expect("one file at a time");
        pick_file(cx, handle, "file299");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                file_and_change(window).0.as_deref(),
                Some("File 300 of 300")
            );
            assert!(header_shown(window, "many/file299.txt"));
            assert!(!header_shown(window, "many/file298.txt"));
        })
        .expect("the last file alone");
    }
}

/// Five commits on `main`, each adding one file of its own, so a review of a
/// range lists exactly the files its commits added.
fn range_fixture() -> (Fixture, [git2::Oid; 5]) {
    let fixture = Fixture::empty();
    let root = fixture.commit("Open the workspace", &[("base.txt", "base\n")]);
    let one = fixture.commit("Add one", &[("one.txt", "one\n")]);
    let two = fixture.commit("Add two", &[("two.txt", "two\n")]);
    let three = fixture.commit("Add three", &[("three.txt", "three\n")]);
    let four = fixture.commit("Add four", &[("four.txt", "four\n")]);
    (fixture, [root, one, two, three, four])
}

fn range_row(oid: &git2::Oid) -> gpui_kit::ElementId {
    history_identity::commit_row(&proofread_git_comparison(oid))
}

fn selected_among(window: &Window, oids: &[git2::Oid]) -> Vec<git2::Oid> {
    oids.iter()
        .copied()
        .filter(|oid| {
            window
                .try_find(range_row(oid))
                .is_some_and(|row| row.selected() == Some(true))
        })
        .collect()
}

fn range_label(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

#[gpui_kit::test]
fn shift_click_selects_a_range_whose_footer_reviews_exactly_those_commits(cx: &mut TestAppContext) {
    let (fixture, commits) = range_fixture();
    let [_, one, two, three, _] = commits;
    let handle = open_and_settle(cx, &fixture, 1);

    cx.update_window(handle, |_, window, cx| {
        window.click(range_row(&three), cx);
        window.click_with_modifiers(range_row(&one), gpui_kit::Modifiers::shift(), cx);
        window.render_frame(cx);
        assert_eq!(window.find("proofread-range-review").disabled(), Some(true));
        assert_eq!(
            range_label(window, "proofread-range-reason").as_deref(),
            Some("Looking for its branch…")
        );
    })
    .expect("select a range with the pointer");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [one, two, three]
    });
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-range-review")
            .is_some_and(|button| button.disabled() != Some(true))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-commit-subject").is_none(),
            "the range's summary replaces the commit's header"
        );
        assert_eq!(
            range_label(window, "proofread-range-title").as_deref(),
            Some("3 commits on main")
        );
        let detail = range_label(window, "proofread-range-detail").expect("the summary's detail");
        assert!(
            detail.starts_with(&format!(
                "{} \u{2013} {} \u{b7} by Ada Lovelace",
                short(&one),
                short(&three)
            )),
            "{detail}"
        );
        for oid in [&one, &two, &three] {
            assert!(
                window
                    .try_find(gpui_kit::ElementId::Name(
                        format!("proofread-range-commit-{}", short(oid)).into()
                    ))
                    .is_some(),
                "the summary lists {}",
                short(oid)
            );
        }
        assert_eq!(
            range_label(window, "proofread-range-review").as_deref(),
            Some("Review 3 commits")
        );
        let summary = window.find("proofread-range-summary").bounds();
        let button = window.find("proofread-range-review").bounds();
        assert!(
            summary.contains(&button.origin) && summary.contains(&button.bottom_right()),
            "the button is in the summary: {button:?} in {summary:?}"
        );
        assert!(
            button.right() > summary.right() - button.size.width * 2.,
            "the button sits at the summary's trailing edge"
        );
        assert_eq!(
            range_label(window, "proofread-range-status").as_deref(),
            Some(
                format!(
                    "3 selected \u{b7} {} clears",
                    proofread_keys::written("Esc")
                )
                .as_str()
            )
        );
    })
    .expect("the range's summary");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-range-totals").is_some()
    });
    let preview = cx
        .update_window(handle, |_, window, _| {
            assert_eq!(range_files(window), ["one.txt", "three.txt", "two.txt"]);
            let totals = range_label(window, "proofread-range-totals").expect("the range's totals");
            assert_eq!(totals, "3 files changed, 3 lines added, 0 lines removed");
            totals
        })
        .expect("the range's combined diff");
    cx.update_window(handle, |_, window, cx| {
        window.press("shift-f10", cx);
    })
    .expect("open the row's menu");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-review-preset/range").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-review-preset/range").label(),
            Some("Review 3 commits")
        );
        window.press("escape", cx);
        window.render_frame(cx);
        window.click_with_modifiers(range_row(&one), gpui_kit::Modifiers::shift(), cx);
        window.render_frame(cx);
        assert!(
            range_label(window, "proofread-range-status").is_some(),
            "the range outlives its menu"
        );
        window.press("enter", cx);
    })
    .expect("review the range with Enter");

    let title = "3 commits on main".to_owned();
    settle_until(cx, handle, |window, _| {
        range_label(window, "proofread-branch-title").as_deref() == Some(title.as_str())
            && range_label(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    cx.update_window(handle, |_, window, _| {
        let detail = range_label(window, "proofread-review-detail").expect("the detail line");
        assert!(
            detail.starts_with(&format!(
                "{} \u{2013} {} \u{b7} by Ada Lovelace",
                short(&one),
                short(&three)
            )),
            "{detail}"
        );
        let names = |path: &str| {
            window
                .find_all_by_role(Role::ListItem)
                .iter()
                .any(|row| row.label().is_some_and(|label| label.ends_with(path)))
        };
        for path in ["one.txt", "two.txt", "three.txt"] {
            assert!(names(path), "{path} is one of the range's changes");
        }
        for path in ["base.txt", "four.txt"] {
            assert!(!names(path), "{path} is outside the range");
        }
        assert_eq!(range_files(window), ["one.txt", "three.txt", "two.txt"]);
        assert_eq!(
            range_label(window, "proofread-diff-totals").as_deref(),
            Some(preview.as_str())
        );
    })
    .expect("the range's review");
}

fn range_files(window: &Window) -> Vec<String> {
    let mut files: Vec<String> = ["base.txt", "one.txt", "two.txt", "three.txt", "four.txt"]
        .into_iter()
        .filter(|path| {
            window
                .try_find(format!("proofread-file-path/{path}"))
                .is_some()
        })
        .map(str::to_owned)
        .collect();
    files.sort();
    files
}

/// Every non-plain fill of a commit row keeps this WCAG contrast against the
/// plain row, so a row's state shows in lightness for a reader who sees no hue.
const ROW_FILL_MIN_CONTRAST: f32 = 1.1;
const RANGE_SELECTED_MIN_CONTRAST: f32 = 1.15;
/// Every pair of plain, hovered, range and selected fills differs by this much
/// in OKLab, in hue as well as lightness: 0.05 is a step told apart at a glance.
const ROW_FILL_MIN_DISTANCE: f32 = 0.05;

#[gpui_kit::test]
fn hover_selected_and_range_rows_are_distinct_in_both_themes(cx: &mut TestAppContext) {
    let (fixture, commits) = range_fixture();
    let [root, one, two, three, four] = commits;
    let handle = open_and_settle(cx, &fixture, 1);
    cx.update_window(handle, |_, window, cx| {
        window.click(range_row(&three), cx);
        window.click_with_modifiers(range_row(&one), gpui_kit::Modifiers::shift(), cx);
    })
    .expect("select a range with the pointer");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [one, two, three]
    });
    for dark in [false, true] {
        cx.update(|cx| {
            let appearance = if dark {
                gpui_kit::WindowAppearance::Dark
            } else {
                gpui_kit::WindowAppearance::Light
            };
            gpui_kit::component::Theme::change(appearance, None, cx);
        });
        cx.update_window(handle, |_, window, cx| {
            window.hover(range_row(&four), cx);
            window.render_frame(cx);
            let bounds = |oid: &git2::Oid| window.find(range_row(oid)).bounds();
            // A row that paints no fill of its own would read as the surface
            // under it and pass for plain, so each state's row must paint one.
            let own = |oid: &git2::Oid, what: &str| {
                support::painted::own_fill_of(window, bounds(oid), 1.)
                    .unwrap_or_else(|| panic!("{what} paints no fill of its own"))
            };
            let fills = [
                (
                    "a plain row",
                    support::painted::fill_of(window, bounds(&root), 1.),
                ),
                ("a hovered row", own(&four, "the hovered row")),
                ("a row in the range", own(&two, "a row in the range")),
                ("the selected row", own(&one, "the selected row")),
            ];
            let theme = if dark { "dark" } else { "light" };
            for (index, (a, first)) in fills.iter().enumerate() {
                for (b, second) in &fills[index + 1..] {
                    let distance = support::painted::oklab_distance(*first, *second);
                    assert!(
                        distance >= ROW_FILL_MIN_DISTANCE,
                        "{theme}: {a} and {b} are {distance:.3} apart in OKLab, under \
                         {ROW_FILL_MIN_DISTANCE} ({first:?} and {second:?})"
                    );
                }
            }
            let plain = fills[0].1;
            for (name, fill) in &fills[1..] {
                let contrast = support::painted::contrast(plain, *fill);
                assert!(
                    contrast >= ROW_FILL_MIN_CONTRAST,
                    "{theme}: {name} is {contrast:.3}:1 against a plain row, under \
                     {ROW_FILL_MIN_CONTRAST}:1"
                );
            }
            let contrast = support::painted::contrast(fills[2].1, fills[3].1);
            assert!(
                contrast >= RANGE_SELECTED_MIN_CONTRAST,
                "{theme}: the range and the selected row are {contrast:.3}:1 apart, under \
                 {RANGE_SELECTED_MIN_CONTRAST}:1"
            );
        })
        .expect("paint the row states");
    }
}

#[gpui_kit::test]
fn the_list_taking_the_keyboard_rings_the_selected_row_and_no_other(cx: &mut TestAppContext) {
    let (fixture, commits) = range_fixture();
    let [root, one, two, _, _] = commits;
    let handle = open_and_settle(cx, &fixture, 1);
    cx.update_window(handle, |_, window, cx| window.click(range_row(&two), cx))
        .expect("select a commit");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [two]
    });
    for dark in [false, true] {
        cx.update(|cx| {
            let appearance = if dark {
                gpui_kit::WindowAppearance::Dark
            } else {
                gpui_kit::WindowAppearance::Light
            };
            gpui_kit::component::Theme::change(appearance, None, cx);
        });
        cx.update_window(handle, |_, window, cx| {
            window.press("down", cx);
            window.press("up", cx);
        })
        .expect("hand the keyboard to the list");
        settle_until(cx, handle, |window, _| {
            selected_among(window, &commits) == [two]
        });
        let (ring, cx_selected) = cx.update(|cx| {
            let theme = gpui_kit::component::Theme::global(cx);
            (theme.ring, theme.list_active)
        });
        cx.update_window(handle, |_, window, _| {
            let theme = if dark { "dark" } else { "light" };
            let ringed = |oid: &git2::Oid| {
                let bounds = window.find(range_row(oid)).bounds();
                support::painted::outlines_around(window, bounds, 1.5)
                    .into_iter()
                    .find(|outline| outline.thickness <= 1.5)
            };
            let outline = ringed(&two)
                .unwrap_or_else(|| panic!("{theme}: the selected row shows no 1 px outline"));
            assert!(
                (outline.thickness - 1.).abs() < 0.1,
                "{theme}: the ring is {} px, not 1",
                outline.thickness
            );
            assert!(
                support::painted::oklab_distance(outline.color, ring) < 0.01,
                "{theme}: the outline is {:?}, not the ring role {ring:?}",
                outline.color
            );
            let selected = cx_selected;
            assert!(
                support::painted::oklab_distance(outline.backdrop, selected) < 0.01,
                "{theme}: the ring is drawn over {:?}, not the selected fill {selected:?}",
                outline.backdrop
            );
            let contrast = support::painted::contrast(outline.color, outline.backdrop);
            assert!(
                contrast >= 3.,
                "{theme}: the ring on the selected fill is {contrast:.2}:1, under 3:1"
            );
            for other in [&root, &one] {
                assert!(
                    ringed(other).is_none(),
                    "{theme}: a row that is not selected shows the ring"
                );
            }
        })
        .expect("paint the ring");
    }
}

#[gpui_kit::test]
fn a_right_click_on_a_sidebar_row_keeps_the_commit_range(cx: &mut TestAppContext) {
    let (fixture, commits) = range_fixture();
    let [_, one, two, three, _] = commits;
    let handle = open_and_settle(cx, &fixture, 1);
    cx.update_window(handle, |_, window, cx| {
        window.click(range_row(&three), cx);
        window.click_with_modifiers(range_row(&one), gpui_kit::Modifiers::shift(), cx);
    })
    .expect("select a range");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits).len() == 3
    });
    cx.update_window(handle, |_, window, cx| {
        window.right_click("proofread-sidebar-ref/refs/heads/main", cx);
        window.render_frame(cx);
    })
    .expect("right-click a sidebar row");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            selected_among(window, &commits),
            [one, two, three],
            "the range is still selected"
        );
        assert!(
            window.try_find("proofread-range-review").is_some(),
            "and its summary is still up"
        );
    })
    .expect("the range outlives the sidebar's menu");
}

#[gpui_kit::test]
fn shift_arrows_extend_the_range_and_esc_or_a_plain_click_clears_it(cx: &mut TestAppContext) {
    let (fixture, commits) = range_fixture();
    let [_, one, two, three, four] = commits;
    let handle = open_and_settle(cx, &fixture, 1);

    cx.update_window(handle, |_, window, cx| {
        window.click(range_row(&three), cx);
        window.press("shift-down", cx);
        window.press("shift-down", cx);
    })
    .expect("extend the selection by keyboard");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [one, two, three]
            && window.try_find("proofread-range-review").is_some()
    });

    cx.update_window(handle, |_, window, cx| window.press("escape", cx))
        .expect("clear the range");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [one]
            && window.try_find("proofread-range-review").is_none()
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("shift-up", cx);
    })
    .expect("extend upwards");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [one, two]
    });
    cx.update_window(handle, |_, window, cx| window.click(range_row(&four), cx))
        .expect("a plain click");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &commits) == [four]
            && window.try_find("proofread-range-review").is_none()
    });
}

#[gpui_kit::test]
fn a_range_across_a_merges_second_parent_cannot_be_reviewed_and_says_why(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() == 5
    });

    cx.update_window(handle, |_, window, cx| {
        window.click(range_row(&merged.merge), cx);
        window.click_with_modifiers(
            range_row(&merged.side_side),
            gpui_kit::Modifiers::shift(),
            cx,
        );
    })
    .expect("select across the merge");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-range-summary").is_some()
    });
    let (warning, background) = cx.update(|cx| {
        let theme = gpui_kit::component::Theme::global(cx);
        (theme.warning, theme.background)
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-range-review").is_none(),
            "the side branch is not on the merge's line of first parents"
        );
        let reason = range_label(window, "proofread-range-reason").expect("the reason");
        assert!(
            reason.contains(&format!(
                "came in through the merge {}",
                short(&merged.merge)
            )) && reason.contains(&short(&merged.side_side)),
            "the reason speaks of the rows: {reason}"
        );
        assert!(!reason.contains("first parent"), "no jargon: {reason}");
        assert_eq!(
            range_label(window, "proofread-range-fix").as_deref(),
            Some("Select the merge\u{2019}s line")
        );
        let summary = window.find("proofread-range-summary").bounds();
        let tone = support::painted::own_fill_of(window, summary, 1.)
            .expect("the summary paints a tone of its own");
        assert!(
            support::painted::oklab_distance(tone, background) >= 0.02
                && support::painted::oklab_distance(tone, warning)
                    < support::painted::oklab_distance(background, warning),
            "the summary's fill {tone:?} is not a warning tone"
        );
        let row = |oid: &git2::Oid| window.find(range_row(oid)).bounds();
        assert!(
            support::painted::own_fill_of(window, row(&merged.merge), 1.).is_some(),
            "the merge's row is on its own line"
        );
        assert!(
            support::painted::own_fill_of(window, row(&merged.main_side), 1.).is_some(),
            "the merge's first side is on its line"
        );
        assert!(
            support::painted::own_fill_of(window, row(&merged.docs_side), 1.).is_none(),
            "the docs side is not on the merge's line, yet its row is tinted"
        );
    })
    .expect("the unavailable range");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-range-fix", cx);
    })
    .expect("select the merge's line");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-range-review")
            .is_some_and(|button| button.disabled() != Some(true))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-range-reason").is_none());
        assert_eq!(
            range_label(window, "proofread-range-review").as_deref(),
            Some("Review 2 commits")
        );
        assert!(window.try_find("proofread-range-fix").is_none());
    })
    .expect("the merge's line");
}

const LONG_SUBJECT: &str = "Teach the scanner to read a tokenizer state that was written by an \
    older release, keep the states it cannot name, and report the ones it dropped to the reader";

/// How many popover-coloured surfaces the last frame painted: a tooltip is
/// one, and nothing in a history draws one when no popup is open.
fn popovers(window: &Window, cx: &gpui_kit::App) -> usize {
    let popover = gpui_kit::component::Theme::global(cx).popover;
    window
        .painted_quads()
        .iter()
        .filter(|quad| quad.background.as_solid() == Some(popover))
        .count()
}

fn rest_on(cx: &mut TestAppContext, handle: AnyWindowHandle, id: gpui_kit::ElementId) {
    cx.update_window(handle, |_, window, cx| {
        window.hover(id, cx);
        window.render_frame(cx);
    })
    .expect("hover the row");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("draw the tooltip");
}

fn menu_open(window: &Window) -> bool {
    !window.find_all_by_role(Role::MenuItem).is_empty()
}

/// Right-click `id` until its menu lists items: its branches are read as the
/// pointer reaches the row, so the first try may draw an empty menu.
fn open_row_menu(cx: &mut TestAppContext, handle: AnyWindowHandle, id: gpui_kit::ElementId) {
    for _ in 0..200 {
        cx.update_window(handle, |_, window, cx| {
            window.hover(id.clone(), cx);
            window.right_click(id.clone(), cx);
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .expect("open the menu");
        cx.run_until_parked();
        if cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                menu_open(window)
            })
            .expect("look at the menu")
        {
            return;
        }
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close the empty menu");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the row's menu never listed an item");
}

/// A history whose newest commit has a long subject and sits under two
/// branches, `topic` (named as asked) and `also`, apart from `main`.
fn overlay_fixture(topic: &str) -> (GraphFixture, String) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Open", &[("app.txt", "one\n")], 1_709_543_520);
    let main = fixture.commit_on_at(
        "HEAD",
        "Add the graph",
        &[("app.txt", "two\n")],
        1_709_543_580,
    );
    let reference = format!("refs/heads/{topic}");
    fixture.branch_at(&reference, root);
    let tip = fixture.commit_on_at(
        &reference,
        LONG_SUBJECT,
        &[("lane.txt", "topic\n")],
        1_709_543_640,
    );
    fixture.branch_at("refs/heads/also", tip);
    (
        GraphFixture {
            fixture,
            root,
            topic: tip,
            released: root,
            merge: main,
        },
        reference,
    )
}

fn open_overlay(cx: &mut TestAppContext, graph: &GraphFixture) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, graph.fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 3
    });
    handle
}

#[gpui_kit::test]
fn no_tooltip_is_drawn_while_a_menu_is_open(cx: &mut TestAppContext) {
    let (graph, _) = overlay_fixture("topic");
    let handle = open_overlay(cx, &graph);
    let row = history_identity::commit_row(&proofread_git_comparison(&graph.topic));
    let other = history_identity::commit_row(&proofread_git_comparison(&graph.root));

    let before = cx
        .update_window(handle, |_, window, cx| popovers(window, cx))
        .expect("count the surfaces");
    rest_on(cx, handle, row.clone());
    let at_rest = cx
        .update_window(handle, |_, window, cx| popovers(window, cx))
        .expect("count the surfaces");
    assert!(at_rest > before, "a cut subject has a tooltip at rest");

    open_row_menu(cx, handle, row.clone());
    let opened = cx
        .update_window(handle, |_, window, cx| popovers(window, cx))
        .expect("count the surfaces");
    rest_on(cx, handle, other);
    rest_on(cx, handle, row);
    cx.update_window(handle, |_, window, cx| {
        assert!(menu_open(window));
        assert_eq!(
            popovers(window, cx),
            opened,
            "a tooltip would be drawn over the menu"
        );
    })
    .expect("the menu open");
}

#[gpui_kit::test]
fn a_row_whose_subject_fits_has_no_tooltip(cx: &mut TestAppContext) {
    let (graph, _) = overlay_fixture("topic");
    let handle = open_overlay(cx, &graph);
    let before = cx
        .update_window(handle, |_, window, cx| popovers(window, cx))
        .expect("count the surfaces");
    rest_on(
        cx,
        handle,
        history_identity::commit_row(&proofread_git_comparison(&graph.root)),
    );
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            popovers(window, cx),
            before,
            "the id and the date are in the header; a short subject has nothing to add"
        );
    })
    .expect("no tooltip");
}

#[gpui_kit::test]
fn the_row_a_menu_is_open_on_is_marked_until_it_closes(cx: &mut TestAppContext) {
    let (graph, _) = overlay_fixture("topic");
    let handle = open_overlay(cx, &graph);
    let target = history_identity::commit_row(&proofread_git_comparison(&graph.root));
    cx.update_window(handle, |_, window, _| {
        assert_ne!(
            window.find(target.clone()).selected(),
            Some(true),
            "the target is not the selection yet"
        );
    })
    .expect("the target before");
    open_row_menu(cx, handle, target.clone());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find(target.clone()).selected(),
            Some(true),
            "the row the menu is about is marked while it is open"
        );
    })
    .expect("the target while open");
    cx.update_window(handle, |_, window, cx| window.press("escape", cx))
        .expect("close the menu");
    settle_until(cx, handle, |window, _| {
        !menu_open(window) && window.find(target.clone()).selected() != Some(true)
    });
}

#[gpui_kit::test]
fn a_click_on_a_branch_pill_selects_its_tip_and_opens_no_menu(cx: &mut TestAppContext) {
    let (graph, reference) = overlay_fixture("topic");
    let handle = open_overlay(cx, &graph);
    let pill = history_identity::ref_chip(&proofread_git_comparison(&graph.topic), &reference);
    cx.update_window(handle, |_, window, cx| window.click(pill.clone(), cx))
        .expect("click the pill");
    settle_until(cx, handle, |window, _| {
        support::is_inspecting(window, &reference)
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!menu_open(window), "a pill is a label: it opens no menu");
        assert_eq!(
            window
                .find(history_identity::commit_row(&proofread_git_comparison(
                    &graph.topic
                )))
                .selected(),
            Some(true)
        );
    })
    .expect("the revealed tip");
}

/// A branch name made to break the menu and the sidebar: right-to-left marks,
/// and a name as long as git allows in a component.
#[cfg(unix)]
fn hostile_names() -> [String; 2] {
    [
        format!("fix/\u{202e}gnp.exe\u{202c}-{}", "x".repeat(30)),
        format!("long/{}", "abcdefghij".repeat(19)),
    ]
}

#[cfg(unix)]
#[gpui_kit::test]
fn hostile_branch_names_keep_one_row_and_a_bounded_width(cx: &mut TestAppContext) {
    for name in hostile_names() {
        let (graph, reference) = overlay_fixture(&name);
        let handle = open_overlay(cx, &graph);
        cx.simulate_window_resize(handle, gpui_kit::size(px(1000.), px(700.)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::show_sidebar(window, cx);
        })
        .expect("show the sidebar");
        let row = history_identity::commit_row(&proofread_git_comparison(&graph.topic));
        open_row_menu(cx, handle, row);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let items = window.find_all_by_role(Role::MenuItem);
            let rem = window.rem_size();
            for item in &items {
                let bounds = item.bounds();
                assert!(
                    bounds.size.height <= rem * 4.,
                    "{name:?}: a menu row of {:?} is {:?} tall: it wrapped",
                    item.label(),
                    bounds.size.height
                );
                assert!(
                    bounds.left() >= px(0.)
                        && bounds.right() <= viewport.width
                        && bounds.bottom() <= viewport.height,
                    "{name:?}: {:?} is outside the window: {bounds:?}",
                    item.label()
                );
                assert!(
                    bounds.size.width <= rem * 26.,
                    "{name:?}: {:?} is {:?} wide",
                    item.label(),
                    bounds.size.width
                );
            }
            let sidebar = window
                .try_find(format!("proofread-sidebar-ref/{reference}"))
                .expect("the sidebar row");
            let normal = window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .expect("the main row");
            assert!(
                sidebar.bounds().size.height <= normal.bounds().size.height * 1.5,
                "{name:?}: the sidebar row wrapped: {:?} against {:?}",
                sidebar.bounds(),
                normal.bounds()
            );
            assert!(sidebar.bounds().right() <= viewport.width);
        })
        .expect("the hostile name");
    }
}

#[gpui_kit::test]
fn a_menu_with_a_long_branch_name_stays_in_the_window(cx: &mut TestAppContext) {
    let name = format!("claude/{}", "tidy-docs-and-make-the-readable-".repeat(2));
    assert!(name.len() >= 70);
    let (graph, _) = overlay_fixture(&name);
    let handle = open_overlay(cx, &graph);
    cx.simulate_window_resize(handle, gpui_kit::size(px(1000.), px(700.)));
    let row = history_identity::commit_row(&proofread_git_comparison(&graph.topic));
    open_row_menu(cx, handle, row);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let viewport = window.viewport_size();
        for item in window.find_all_by_role(Role::MenuItem) {
            let bounds = item.bounds();
            assert!(
                bounds.left() >= px(0.)
                    && bounds.top() >= px(0.)
                    && bounds.right() <= viewport.width
                    && bounds.bottom() <= viewport.height,
                "{:?} is outside the {viewport:?} window: {bounds:?}",
                item.label()
            );
        }
    })
    .expect("the long name");
    let heading = format!("proofread-review-heading/{name}");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find(heading.clone()).label(),
            Some(name.as_str()),
            "the accessible name keeps the whole branch name"
        );
    })
    .expect("the heading");
    let opened = cx
        .update_window(handle, |_, window, cx| popovers(window, cx))
        .expect("count the surfaces");
    rest_on(cx, handle, heading.into());
    cx.update_window(handle, |_, window, cx| {
        assert!(
            popovers(window, cx) > opened,
            "a cut name shows whole in a tooltip"
        );
    })
    .expect("the tooltip");
}

#[gpui_kit::test]
fn the_commit_header_is_two_lines_with_the_time_relative_and_the_date_in_its_name(
    cx: &mut TestAppContext,
) {
    let (fixture, commits) = aged_fixture(&[300, 10]);
    let handle = open_at_now(cx, &fixture, 2);
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&commits[0])),
            cx,
        );
    })
    .expect("select the older commit");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("Change 0")
            && window.try_find("proofread-commit-totals").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let attribution = window.find("proofread-commit-attribution");
        let label = attribution.label().expect("the attribution is named");
        assert!(
            label.starts_with("Ada Lovelace · 5 minutes ago"),
            "the time is relative: {label}"
        );
        assert!(
            label.contains("2027-01-15 08:55"),
            "the absolute date is in its name: {label}"
        );
        let subject = window.find("proofread-commit-subject").bounds();
        let attribution = attribution.bounds();
        let target = window.find("proofread-comparison-target").bounds();
        let totals = window.find("proofread-commit-totals").bounds();
        assert!(
            attribution.top() >= subject.bottom() - px(1.),
            "the facts are on a second line: {attribution:?} under {subject:?}"
        );
        for (name, line) in [("target", target), ("totals", totals)] {
            assert!(
                (line.top() - attribution.top()).abs() < px(6.),
                "{name} shares the second line: {line:?} vs {attribution:?}"
            );
        }
        let header = window.find("proofread-commit-metadata").bounds();
        assert!(
            header.bottom() - subject.top() < subject.size.height * 3.5,
            "the header is two text lines tall: {header:?}"
        );
    })
    .expect("the header");
}

#[gpui_kit::test]
fn the_commit_header_scrolls_away_and_returns_above_the_diff(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let first = fixture.commit(
        &format!(
            "First commit\n\n{}",
            "A long paragraph in the commit message. ".repeat(300)
        ),
        &[("note", "before")],
    );
    let changes = (0..100).map(|i| format!("Line {i}\n")).collect::<String>();
    fixture.commit(
        "Explain the change\n\nFirst line\nSecond line\nThird line\nFourth line\nLast line",
        &[("note", &changes)],
    );
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path())
    })
    .expect("open the repository");
    settle_until(cx, handle, |window, _| {
        window.try_find("diff-body").is_some()
    });
    let wheel = |cx: &mut TestAppContext, dy| {
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(dy))),
                cx,
            );
        })
        .expect("wheel over the diff");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render after scrolling");
    };
    let header = "proofread-commit-metadata";
    let page = "proofread-commit-page";
    wheel(cx, -500.);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.find(header).bounds().bottom() <= window.find(page).bounds().top(),
            "the whole header leaves the pane"
        );
        assert_eq!(
            window.find("proofread-comparison-region").bounds().top(),
            window.find(page).bounds().top()
        );
    })
    .expect("the diff owns the pane");
    wheel(cx, -500.);
    wheel(cx, 50.);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.find(header).bounds().bottom() <= window.find(page).bounds().top(),
            "scrolling within the patch does not reopen the header"
        );
    })
    .expect("read within the patch");
    for _ in 0..3 {
        wheel(cx, 5000.);
        // On macOS a scroll area keeps the wheel for a quarter of a second
        // after it moved, as that system's own do: the page takes the next
        // scroll, not the rest of this one.
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
    }
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find(header).bounds().top(),
            window.find(page).bounds().top(),
            "the header returns at the top"
        );
    })
    .expect("read the message again");
    wheel(cx, -500.);
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_git_comparison(&first)),
            cx,
        );
    })
    .expect("select a different commit");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-commit-subject").label() == Some("First commit")
    });
    cx.update_window(handle, |_, window, cx| {
        let viewport = window.find(page).bounds();
        let intro = window.find(header).bounds();
        assert_eq!(
            intro.top(),
            viewport.top(),
            "the next commit starts at its header"
        );
        assert!(
            intro.size.height > viewport.size.height,
            "the long message is not clipped to a preview"
        );
        window.scroll(
            page,
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), -intro.size.height)),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-comparison-region").bounds().top(),
            viewport.top()
        );
    })
    .expect("read through a long message into the diff");
}

#[gpui_kit::test]
fn a_merges_review_item_names_the_parent_it_compares_against(cx: &mut TestAppContext) {
    let (fixture, merged) = merge_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    let row = proofread_git_comparison(&merged.merge);
    settle_until(cx, handle, |window, _| {
        window
            .try_find(proofread::identity::parent_choice(
                &row,
                &merged.parents()[0].to_string(),
            ))
            .is_some()
    });
    for (index, parent) in merged.parents().iter().enumerate().take(2) {
        if index > 0 {
            cx.update_window(handle, |_, window, cx| {
                window.click(
                    proofread::identity::parent_choice(&row, &parent.to_string()),
                    cx,
                );
            })
            .expect("choose the parent");
            settle_until(cx, handle, |window, _| {
                window
                    .find(proofread::identity::parent_choice(
                        &row,
                        &parent.to_string(),
                    ))
                    .checked()
                    == Some(true)
            });
        }
        cx.update_window(handle, |_, window, cx| {
            support::open_main_choices(window, cx, "proofread-review-menu");
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("proofread-review-preset/commit").label(),
                Some(format!("This merge against parent {}", index + 1).as_str())
            );
        })
        .expect("the Review menu");
        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("close the menu");
    }
}

/// `main` with a commit of its own, and `topic` forked from the root with
/// three commits: the root, `main`'s commit, then `[one, two, three]`.
fn preview_fixture() -> (Fixture, [git2::Oid; 5]) {
    let fixture = Fixture::empty();
    let root = fixture.commit_on_at("HEAD", "Open", &[("base.txt", "base\n")], 1_709_543_520);
    let main = fixture.commit_on_at("HEAD", "Main moves", &[("m.txt", "m\n")], 1_709_543_580);
    fixture.branch_at("refs/heads/topic", root);
    let one = fixture.commit_on_at(
        "refs/heads/topic",
        "Topic one",
        &[("one.txt", "1\n")],
        1_709_543_640,
    );
    let two = fixture.commit_on_at(
        "refs/heads/topic",
        "Topic two",
        &[("two.txt", "2\n")],
        1_709_543_700,
    );
    let three = fixture.commit_on_at(
        "refs/heads/topic",
        "Topic three",
        &[("three.txt", "3\n")],
        1_709_543_760,
    );
    (fixture, [root, main, one, two, three])
}

fn filled_among(window: &Window, oids: &[git2::Oid]) -> Vec<git2::Oid> {
    oids.iter()
        .copied()
        .filter(|oid| {
            let bounds = window.find(range_row(oid)).bounds();
            support::painted::own_fill_of(window, bounds, 1.).is_some()
        })
        .collect()
}

#[gpui_kit::test]
fn a_highlighted_menu_item_tints_the_rows_it_would_review_until_the_menu_closes(
    cx: &mut TestAppContext,
) {
    let (fixture, commits) = preview_fixture();
    let [root, main, one, two, three] = commits;
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 5
    });
    // The commit on screen is one the menu does not list, so its own fill is
    // not mistaken for a tint.
    cx.update_window(handle, |_, window, cx| window.click(range_row(&root), cx))
        .expect("show the root");
    settle_until(cx, handle, |window, _| {
        selected_among(window, &[root]) == [root]
    });
    for _ in 0..200 {
        open_row_menu(cx, handle, range_row(&two));
        let listed = cx
            .update_window(handle, |_, window, _| {
                window
                    .try_find("proofread-review-preset/up-to-here")
                    .is_some()
            })
            .expect("look at the menu");
        if listed {
            break;
        }
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close the menu");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let highlight = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(handle, |_, window, cx| {
            window.hover(id, cx);
            window.render_frame(cx);
        })
        .expect("highlight the item");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            filled_among(window, &[main, one, three])
        })
        .expect("the rows' fills")
    };
    assert_eq!(
        highlight(cx, "proofread-review-preset/up-to-here"),
        [one],
        "up to this commit holds the commit before the one the menu is on"
    );
    assert_eq!(
        highlight(cx, "proofread-review-preset/to-tip"),
        [three],
        "this commit to the tip holds the commits after it"
    );
    assert_eq!(
        highlight(cx, "proofread-review-preset/branch"),
        [one, three],
        "the whole branch holds its own commits, not the default branch's"
    );
    cx.update_window(handle, |_, window, cx| window.press("escape", cx))
        .expect("close the menu");
    settle_until(cx, handle, |window, _| {
        !menu_open(window) && filled_among(window, &[main, one, three]).is_empty()
    });
}

#[cfg(unix)]
fn raw_path(path: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    std::ffi::OsString::from_vec(path.to_vec()).into()
}
