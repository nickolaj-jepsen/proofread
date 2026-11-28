//! UI integration tests: plugin-provided file filters and finding actions, used
//! through the workspace's own controls.
//!
//! Every test drives the production Proofread window as a reviewer does, with
//! the real example package (`fixtures/review-tools-plugin`) loaded by the real
//! host, a real temporary repository for local review, and a controlled local
//! endpoint in place of GitHub. What is asserted is what the reviewer sees and
//! presses, what is persisted, and what the endpoint received. Nothing here
//! reaches github.com or the system clipboard.
//!
//! The example answers at once unless it is installed with `HOLD`, which makes
//! its answers late the way a plugin waiting for its own work would be: a click
//! on its view then releases them.

mod support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window};
use proofread::{ExtensionSources, StateStore};
use support::github::{GitHub, PrFile, PullRequest};
use tempfile::TempDir;

const TOOLS_PLUGIN: &str = "dev.proofread.example.review-tools";
const TOOLS_NAME: &str = "Example review tools";

const LIB_BEFORE: &str = "fn one() {}\nfn two() {}\n";
const LIB_AFTER: &str = "fn one() {}\n// TODO: handle errors\nfn two() {}\n";
const UTIL_BEFORE: &str = "fn util() {}\n";
const UTIL_AFTER: &str = "fn util() { 1 }\n";
const API_BEFORE: &str = "fn api() {}\n";
const API_AFTER: &str = "fn api() { 2 }\n";
const EXTRA_TEST: &str = "fn extra() {}\n";
const GUIDE: &str = "# Guide\nFIXME: write this\n";

const DOCS: &str = "docs/guide.md";
const LIB: &str = "src/lib.rs";
const UTIL: &str = "src/util.rs";
const API: &str = "tests/api.rs";
const EXTRA: &str = "tests/extra.rs";

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";

// ---------------------------------------------------------------------------
// The repository, the package and the window
// ---------------------------------------------------------------------------

fn entry(path: &str, id: git2::Oid) -> git2::IndexEntry {
    git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100_644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn tree<'repo>(repository: &'repo git2::Repository, files: &[(&str, &[u8])]) -> git2::Tree<'repo> {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, bytes) in files {
        let id = repository.blob(bytes).expect("a blob");
        index.add(&entry(path, id)).expect("an entry");
    }
    let id = index.write_tree_to(repository).expect("a tree");
    repository.find_tree(id).expect("the tree")
}

/// What `topic` holds; `lib`, `util` and `api` vary between commits.
fn topic_files<'a>(lib: &'a str, util: &'a str, api: &'a str) -> Vec<(&'a str, &'a [u8])> {
    vec![
        (LIB, lib.as_bytes()),
        (UTIL, util.as_bytes()),
        (API, api.as_bytes()),
        (EXTRA, EXTRA_TEST.as_bytes()),
        (DOCS, GUIDE.as_bytes()),
    ]
}

/// ```text
/// root --- main
///      \-- topic (src/lib.rs with a TODO, src/util.rs and tests/api.rs
///                 edited, tests/extra.rs and docs/guide.md added)
/// ```
struct Repository {
    dir: TempDir,
}

impl Repository {
    fn new() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
        let signature = signature(1_709_543_520);
        let root_tree = tree(
            &repository,
            &[
                (LIB, LIB_BEFORE.as_bytes()),
                (UTIL, UTIL_BEFORE.as_bytes()),
                (API, API_BEFORE.as_bytes()),
            ],
        );
        let root = repository
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "Open the workspace",
                &root_tree,
                &[],
            )
            .expect("the root commit");
        let root_commit = repository.find_commit(root).expect("the root");
        let topic_tree = tree(&repository, &topic_files(LIB_AFTER, UTIL_AFTER, API_AFTER));
        repository
            .commit(
                Some("refs/heads/topic"),
                &signature,
                &signature,
                "Propose changes",
                &topic_tree,
                &[&root_commit],
            )
            .expect("the topic commit");
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("populate the working tree");
        drop((root_commit, root_tree, topic_tree));
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Commit on `topic`, on top of what it has, as an author pushing.
    fn advance(&self, message: &str, lib: &str, util: &str, api: &str) {
        let repository = git2::Repository::open(self.path()).expect("the repository");
        let parent = repository
            .find_reference("refs/heads/topic")
            .and_then(|reference| reference.peel_to_commit())
            .expect("the topic tip");
        let tree = tree(&repository, &topic_files(lib, util, api));
        let signature = signature(1_709_543_999);
        repository
            .commit(
                Some("refs/heads/topic"),
                &signature,
                &signature,
                message,
                &tree,
                &[&parent],
            )
            .expect("a commit on topic");
    }
}

fn signature(seconds: i64) -> git2::Signature<'static> {
    git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(seconds, 60),
    )
    .expect("a signature")
}

fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a directory");
    for entry in std::fs::read_dir(from).expect("read a directory") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("an entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a file");
        }
    }
}

fn workspace_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(name)
}

/// One copy of the example package, changed to be another plugin or to behave
/// another way.
#[derive(Clone)]
struct Package {
    /// The directory the package is installed in.
    directory: &'static str,
    plugin: &'static str,
    name: &'static str,
    filter_mode: &'static str,
    hold: bool,
}

impl Package {
    /// The example as it is shipped.
    fn example() -> Self {
        Self {
            directory: "review-tools-plugin",
            plugin: TOOLS_PLUGIN,
            name: TOOLS_NAME,
            filter_mode: "normal",
            hold: false,
        }
    }

    fn filter_mode(mut self, mode: &'static str) -> Self {
        self.filter_mode = mode;
        self
    }

    fn held(mut self) -> Self {
        self.hold = true;
        self
    }

    /// Another plugin, from the same source: its filters share ids with the
    /// first one's.
    fn second() -> Self {
        Self {
            directory: "second-review-tools",
            plugin: "dev.proofread.example.second-tools",
            name: "Second review tools",
            filter_mode: "normal",
            hold: false,
        }
    }

    fn install(&self, into: &Path) {
        let target = into.join(self.directory);
        copy_directory(&workspace_dir("fixtures/review-tools-plugin"), &target);
        let manifest = std::fs::read_to_string(target.join("gpui-shell.json")).unwrap();
        let manifest = manifest
            .replace(TOOLS_PLUGIN, self.plugin)
            .replace(&format!("\"{TOOLS_NAME}\""), &format!("\"{}\"", self.name));
        std::fs::write(target.join("gpui-shell.json"), manifest).unwrap();
        let main = std::fs::read_to_string(target.join("main.js")).unwrap();
        let main = main
            .replace(
                "const FILTER_MODE = \"normal\";",
                &format!("const FILTER_MODE = \"{}\";", self.filter_mode),
            )
            .replace(
                "const HOLD = false;",
                &format!("const HOLD = {};", self.hold),
            );
        assert!(main.contains(self.filter_mode));
        std::fs::write(target.join("main.js"), main).unwrap();
    }
}

/// The application's own directories, which outlive a window: its state, the
/// bundled plugins (the real ones, and any example packages shipped with it)
/// and the directory a reviewer installs plugins into.
struct World {
    dir: TempDir,
    api: Option<String>,
}

impl World {
    fn new(bundled: &[Package], installed: &[Package]) -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        copy_directory(&workspace_dir("plugins"), &dir.path().join("bundled"));
        for package in bundled {
            package.install(&dir.path().join("bundled"));
        }
        std::fs::create_dir_all(dir.path().join("plugins")).unwrap();
        for package in installed {
            package.install(&dir.path().join("plugins"));
        }
        Self { dir, api: None }
    }

    /// The example package, shipped with the application.
    fn bundled() -> Self {
        Self::new(&[Package::example()], &[])
    }

    fn serving(mut self, github: &GitHub) -> Self {
        self.api = Some(github.url());
        self
    }

    fn sources(&self) -> ExtensionSources {
        let root = self.dir.path();
        let sources = ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(root.join("bundled"));
        match &self.api {
            Some(api) => sources.with_forge_api_base("github", api.clone()),
            None => sources,
        }
    }

    fn open(&self, cx: &mut TestAppContext) -> AnyWindowHandle {
        self.open_view(cx).0
    }

    fn open_view(
        &self,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, gpui_kit::Entity<proofread::Proofread>) {
        cx.update(proofread::init);
        let store = StateStore::at(self.dir.path().join("state/workspace.json"));
        let (handle, view) = cx
            .update(|cx| proofread::open_with_state(self.sources(), Some(store), cx))
            .expect("open the production Proofread window");
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        (handle, view)
    }

    fn files_in(&self, directory: &str) -> Vec<PathBuf> {
        std::fs::read_dir(self.dir.path().join("state").join(directory))
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    fn coverage_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files: Vec<_> = self
            .files_in("coverage")
            .into_iter()
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        files.sort();
        files
    }

    fn draft_text(&self) -> String {
        self.files_in("drafts")
            .into_iter()
            .filter(|path| !path.to_string_lossy().ends_with(".replies.json"))
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect()
    }
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = cx
        .update_window(handle, |_, window, _| visible_labels(window))
        .unwrap_or_default();
    panic!("the workspace did not reach the expected state within 30 s; it shows {seen:#?}");
}

/// Let queued work run and a few frames draw, with nothing expected to change.
fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..6 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
    }
}

fn label_of(window: &Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

fn visible_labels(window: &Window) -> Vec<String> {
    let mut labels = Vec::new();
    for role in [
        Role::Group,
        Role::ListItem,
        Role::Button,
        Role::Status,
        Role::Alert,
        Role::Label,
    ] {
        for element in window.find_all_by_role(role) {
            if element.visible()
                && let Some(label) = element.label()
            {
                labels.push(label.to_owned());
            }
        }
    }
    labels
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.input(text, cx);
        window.render_frame(cx);
    })
    .expect("type");
    cx.run_until_parked();
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id.to_owned(), cx);
        window.render_frame(cx);
    })
    .unwrap_or_else(|error| panic!("click {id}: {error}"));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

#[allow(dead_code)] // used by the finding-action tests below
fn tab_to(window: &mut Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..160 {
        window.render_frame(cx);
        if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
            return;
        }
        window.press("tab", cx);
    }
    panic!("{id} is not reachable with Tab");
}

fn open_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, repository: &Repository) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-open-repository", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(repository.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-compare-branches").is_some()
    });
}

/// Choose `target` and `feature` and wait for the comparison's files.
fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    click(cx, handle, "proofread-compare-branches");
    for row in [
        format!("proofread-branch-target/refs/heads/{target}"),
        format!("proofread-branch-feature/refs/heads/{feature}"),
    ] {
        settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
        click(cx, handle, &row);
    }
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-review").is_some()
    });
}

/// Open the repository and review `topic` against `main`.
fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle, repository: &Repository) {
    open_repository(cx, handle, repository);
    compare(cx, handle, "main", "topic");
}

fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-draft-toggle").is_some()
    });
}

fn connect_account(cx: &mut TestAppContext, view: &gpui_kit::Entity<proofread::Proofread>) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| host.connect_forge_account("github", TOKEN))
    })
    .expect("keep the account");
}

#[allow(dead_code)] // used by the finding-action tests below
fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let shown = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-draft-panel").is_some()
        })
        .unwrap();
    if !shown {
        press(cx, handle, "ctrl-alt-d");
    }
    settle_until(cx, handle, |window| {
        window.try_find("proofread-draft-panel").is_some()
    });
}

#[allow(dead_code)] // used by the finding-action tests below
fn draft_rows(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|element| element.visible())
        .filter_map(|element| element.label().map(str::to_owned))
        .filter(|label| label.contains("Written against"))
        .collect()
}

/// The visible list row of the changed file `path`, as a screen reader names
/// it: "Modified: src/lib.rs", with its coverage after a comma.
fn row_of(window: &Window, path: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|element| element.visible())
        .find(|element| {
            element.label().is_some_and(|label| {
                label.contains(&format!(": {path}"))
                    && !label.contains("Written against")
                    && !label.starts_with("From ")
            })
        })
}

fn file_row(window: &Window, path: &str) -> String {
    row_of(window, path)
        .unwrap_or_else(|| panic!("a visible row for {path}: {:#?}", visible_labels(window)))
        .label()
        .unwrap()
        .to_owned()
}

#[allow(dead_code)] // used by the finding-action tests below
fn click_element(window: &mut Window, element: &ElementSnapshot, cx: &mut gpui_kit::App) {
    let center = element.bounds().center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// Select the file `path` as a reviewer clicks its row.
#[allow(dead_code)] // used by the finding-action tests below
fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let row = row_of(window, path)
            .unwrap_or_else(|| panic!("a row for {path}: {:#?}", visible_labels(window)));
        click_element(window, &row, cx);
        window.render_frame(cx);
    })
    .unwrap_or_else(|error| panic!("open {path}: {error}"));
    settle_until(cx, handle, |window| {
        row_of(window, path).is_some_and(|row| row.selected() == Some(true))
    });
}

fn total(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-total")
}

/// The slow clock the window runs while it is open.
fn tick(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// The author pushes, the window notices, and the reviewer presses Update.
fn update_review(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    repository: &Repository,
    lib: &str,
    util: &str,
    api: &str,
) {
    repository.advance("Push again", lib, util, api);
    tick(cx, handle);
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").is_some()
    });
    click(cx, handle, "proofread-revision-update");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
    });
}

fn draft_count(window: &Window) -> String {
    label_of(window, "proofread-draft-toggle").unwrap_or_default()
}

fn reachable(window: &Window, id: &str) -> bool {
    let viewport = window.viewport_size();
    window.try_find(id.to_owned()).is_some_and(|element| {
        let bounds = element.bounds();
        element.visible()
            && bounds.bottom() <= viewport.height
            && bounds.right() <= viewport.width
            && bounds.origin.y >= gpui_kit::px(0.)
    })
}

/// Press `button` in the production plugin sheet, then close the sheet.
fn sheet_click(cx: &mut TestAppContext, handle: AnyWindowHandle, button: &str) {
    click(cx, handle, "proofread-plugins");
    // The sheet's list scrolls: turn the wheel until the control is on screen.
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..60 {
            window.render_frame(cx);
            let inside_list = window.try_find(button.to_owned()).is_some_and(|element| {
                let list = window.find("plugins-list").bounds();
                let bounds = element.bounds();
                bounds.origin.y >= list.origin.y && bounds.bottom() <= list.bottom()
            });
            if inside_list && reachable(window, button) {
                break;
            }
            window.scroll(
                "plugins-list",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-80.),
                )),
                cx,
            );
            window.render_frame(cx);
        }
    })
    .unwrap();
    click(cx, handle, button);
    click(cx, handle, "plugins-close");
    settle_frames(cx, handle);
}

/// Approve (or load again) the plugin `id` through the plugin sheet.
fn approve(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    sheet_click(cx, handle, &format!("plugin-approve-{id}"));
}

/// Disable the plugin `id` through the plugin sheet.
fn disable(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    sheet_click(cx, handle, &format!("plugin-unload-{id}"));
}

// ---------------------------------------------------------------------------
// Helpers for the filter control
// ---------------------------------------------------------------------------

/// The changed files the list shows, in order, from the rows a reader can see.
fn listed_paths(window: &Window) -> Vec<&'static str> {
    [DOCS, LIB, UTIL, API, EXTRA]
        .into_iter()
        .filter(|path| row_of(window, path).is_some())
        .collect()
}

fn filter_summary(window: &Window) -> Option<String> {
    label_of(window, "proofread-file-filter-summary")
}

fn filter_note(window: &Window) -> Option<String> {
    label_of(window, "proofread-file-filter-note")
}

/// Open the filter chooser from the keyboard and choose by typing its name.
fn choose_filter_by_keyboard(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    press(cx, handle, "ctrl-alt-j");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    type_text(cx, handle, name);
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        filter_summary(window).is_some_and(|text| text.starts_with("Showing"))
    });
}

#[gpui_kit::test]
fn a_plugin_filter_is_chosen_by_keyboard_and_the_list_says_what_it_hides(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS, LIB, UTIL, API, EXTRA]);
        assert!(
            label_of(window, "proofread-file-filter-open")
                .is_some_and(|name| name.contains("Now: All files")),
            "the list's header offers the filter control, named with what it shows now"
        );
        assert_eq!(total(window).as_deref(), Some("0 of 5 files reviewed"));
    })
    .unwrap();

    choose_filter_by_keyboard(cx, handle, "Tests only");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [API, EXTRA]);
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.starts_with(
                "Showing 2 of 5 files · filter: Tests only (plugin Example review tools)"
            ),
            "{summary}"
        );
        assert!(summary.contains("Show all"), "{summary}");
        assert!(summary.contains("Hidden: 3 not reviewed."), "{summary}");
        assert_eq!(
            total(window).as_deref(),
            Some("0 of 5 files reviewed"),
            "the coverage total still counts every file"
        );
        let note = filter_note(window).unwrap();
        assert!(note.contains("selection moved to tests/api.rs"), "{note}");
    })
    .unwrap();
}

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        head_ref: "pr-reader",
        head_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
        merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        files: vec![
            PrFile {
                path: DOCS,
                previous: None,
                status: "added",
                old: None,
                new: Some(GUIDE),
            },
            PrFile {
                path: LIB,
                previous: None,
                status: "modified",
                old: Some(LIB_BEFORE),
                new: Some(LIB_AFTER),
            },
            PrFile {
                path: UTIL,
                previous: None,
                status: "modified",
                old: Some(UTIL_BEFORE),
                new: Some(UTIL_AFTER),
            },
            PrFile {
                path: API,
                previous: None,
                status: "modified",
                old: Some(API_BEFORE),
                new: Some(API_AFTER),
            },
            PrFile {
                path: EXTRA,
                previous: None,
                status: "added",
                old: None,
                new: Some(EXTRA_TEST),
            },
        ],
    }
}

fn picker_labels(window: &mut Window) -> Vec<String> {
    window
        .within("proofread-picker")
        .find_all_by_role(Role::Button)
        .into_iter()
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn on_a_pull_request_the_filter_is_chosen_with_the_pointer_and_its_provider_is_named(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);

    click(cx, handle, "proofread-file-filter-open");
    cx.update_window(handle, |_, window, _| {
        let choices = picker_labels(window);
        assert_eq!(
            choices,
            [
                "Filter: All files",
                "Filter: Tests only · from Example review tools (plugin)",
                "Filter: Docs only · from Example review tools (plugin)",
            ],
            "All files is first; every plugin choice names its provider"
        );
    })
    .unwrap();
    click(
        cx,
        handle,
        &format!("proofread-file-filter-choice/{TOOLS_PLUGIN}/docs-only"),
    );
    settle_until(cx, handle, |window| filter_summary(window).is_some());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS]);
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.starts_with(
                "Showing 1 of 5 files · filter: Docs only (plugin Example review tools)"
            ),
            "{summary}"
        );
        assert!(
            label_of(window, "proofread-file-filter-open")
                .is_some_and(|name| name.contains("Docs only · from Example review tools (plugin)")),
            "the control names the filter and its provider"
        );
    })
    .unwrap();

    click(cx, handle, "proofread-file-filter-clear");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS, LIB, UTIL, API, EXTRA]);
        assert!(filter_summary(window).is_none());
        assert_eq!(
            filter_note(window).as_deref(),
            Some("All files are listed again.")
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "choosing a filter sends nothing to GitHub"
    );
}

fn coverage_notice(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-notice")
}

#[gpui_kit::test]
fn next_unreviewed_stays_inside_the_listed_files_and_says_when_unreviewed_files_are_hidden(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    choose_filter_by_keyboard(cx, handle, "Tests only");

    // The selection moved to the first listed file; `r` marks it and goes on to
    // the next listed one, never to a hidden file.
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(file_row(window, API), "Modified: tests/api.rs, reviewed");
        assert!(
            row_of(window, EXTRA).is_some_and(|row| row.selected() == Some(true)),
            "{:#?}",
            visible_labels(window)
        );
    })
    .unwrap();

    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        let notice = coverage_notice(window).unwrap_or_default();
        assert!(
            notice.contains("No listed file follows that is not reviewed."),
            "{notice}"
        );
        assert!(
            notice.contains("3 not reviewed files are hidden by the filter; choose Show all"),
            "{notice}"
        );
        assert_eq!(
            listed_paths(window),
            [API, EXTRA],
            "it did not leave the filter"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 files reviewed (2 by you, manually)")
        );
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.contains("Showing 2 of 5 files") && summary.contains("Hidden: 3 not reviewed."),
            "{summary}"
        );
    })
    .unwrap();
}

fn write_comparison_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    press(cx, handle, "ctrl-alt-c");
    type_text(cx, handle, text);
    press(cx, handle, "ctrl-enter");
}

fn selected_path(window: &Window) -> Option<&'static str> {
    [DOCS, LIB, UTIL, API, EXTRA]
        .into_iter()
        .find(|path| row_of(window, path).is_some_and(|row| row.selected() == Some(true)))
}

fn filter_is_offered(window: &Window) -> bool {
    window.try_find("proofread-file-filter-open").is_some()
}

#[gpui_kit::test]
fn disabling_the_plugin_with_its_filter_active_restores_every_file_and_keeps_the_draft(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    write_comparison_finding(cx, handle, "A finding written before the filter.");
    choose_filter_by_keyboard(cx, handle, "Tests only");
    press(cx, handle, "r");
    let draft = world.draft_text();
    let coverage = world.coverage_bytes();
    assert!(
        draft.contains("A finding written before the filter."),
        "{draft}"
    );
    assert!(!coverage.is_empty(), "a mark was recorded");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_path(window), Some(EXTRA));
        assert_eq!(listed_paths(window), [API, EXTRA]);
    })
    .unwrap();

    disable(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS, LIB, UTIL, API, EXTRA]);
        assert_eq!(
            selected_path(window),
            Some(EXTRA),
            "the same file stays selected"
        );
        assert!(filter_summary(window).is_none());
        let note = filter_note(window).unwrap();
        assert!(
            note.contains("The filter Tests only went away with its plugin Example review tools"),
            "{note}"
        );
        assert!(
            !filter_is_offered(window),
            "a disabled plugin offers no filter"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 5 files reviewed (1 by you, manually)")
        );
        assert!(
            draft_count(window).contains("1 private finding"),
            "{}",
            draft_count(window)
        );
    })
    .unwrap();
    assert_eq!(world.draft_text(), draft, "the draft is byte-identical");
    assert_eq!(
        world.coverage_bytes(),
        coverage,
        "coverage is byte-identical"
    );

    // Navigation is usable again: the next file is the next file of the review.
    press(cx, handle, "[");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_path(window), Some(API));
    })
    .unwrap();
    press(cx, handle, "[");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_path(window),
            Some(UTIL),
            "hidden files are reachable again"
        );
    })
    .unwrap();

    // Loading it again restores the option, not the old choice.
    approve(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, _| {
        assert!(filter_is_offered(window));
        assert!(
            filter_summary(window).is_none(),
            "the choice did not come back by itself"
        );
    })
    .unwrap();
    choose_filter_by_keyboard(cx, handle, "Docs only");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS])
    })
    .unwrap();
}

fn a_bad_filter_leaves_every_file_and_the_draft_alone(
    cx: &mut TestAppContext,
    mode: &'static str,
    why: &str,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().filter_mode(mode)], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    write_comparison_finding(cx, handle, "Mine.");
    let draft = world.draft_text();

    press(cx, handle, "ctrl-alt-j");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    type_text(cx, handle, "Tests only");
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| filter_note(window).is_some());
    cx.update_window(handle, |_, window, _| {
        let note = filter_note(window).unwrap();
        assert!(note.contains("did not work"), "{mode}: {note}");
        assert!(note.contains(why), "{mode}: {note}");
        assert!(note.contains("Example review tools"), "{mode}: {note}");
        assert_eq!(
            listed_paths(window),
            [DOCS, LIB, UTIL, API, EXTRA],
            "{mode}"
        );
        assert!(filter_summary(window).is_none(), "{mode}");
    })
    .unwrap();
    assert_eq!(world.draft_text(), draft, "{mode}");
}

#[gpui_kit::test]
fn a_filter_that_throws_leaves_every_file_and_the_draft_alone(cx: &mut TestAppContext) {
    a_bad_filter_leaves_every_file_and_the_draft_alone(cx, "throw", "the filter broke");
}

#[gpui_kit::test]
fn a_filter_answering_in_the_wrong_schema_is_refused_and_says_why(cx: &mut TestAppContext) {
    a_bad_filter_leaves_every_file_and_the_draft_alone(
        cx,
        "schema",
        "schema is `proofread.file-filter-result/2`",
    );
}

#[gpui_kit::test]
fn a_filter_keeping_a_file_it_was_never_sent_is_refused_and_says_why(cx: &mut TestAppContext) {
    a_bad_filter_leaves_every_file_and_the_draft_alone(
        cx,
        "unknown",
        "names a file the request did not carry",
    );
}

#[gpui_kit::test]
fn updating_the_review_with_a_filter_active_recomputes_it_and_the_notice_still_appears(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    write_comparison_finding(cx, handle, "Mine, before the update.");
    choose_filter_by_keyboard(cx, handle, "Tests only");
    let draft = world.draft_text();

    // The author pushes: a test and a source file change. The notice is the
    // core's own, whatever filter is on; Update applies it.
    update_review(
        cx,
        handle,
        &repository,
        "fn one() { 3 }\n",
        UTIL_AFTER,
        "fn api() { 4 }\n",
    );
    settle_until(cx, handle, |window| {
        filter_summary(window).is_some_and(|text| text.starts_with("Showing 2 of 5 files"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            listed_paths(window),
            [API, EXTRA],
            "the filter was recomputed"
        );
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.contains("Hidden: 3 not reviewed · 1 changed in the update."),
            "a hidden file that changed in the update is counted: {summary}"
        );
        assert!(
            file_row(window, API).contains("changed since your last read"),
            "{}",
            file_row(window, API)
        );
        assert!(draft_count(window).contains("1 private finding"));
    })
    .unwrap();
    assert!(
        world.draft_text().contains("Mine, before the update."),
        "the finding survived the update: {draft}"
    );
}

#[gpui_kit::test]
fn a_late_answer_for_the_comparison_before_an_update_is_dropped(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().held()], &[]);
    let (handle, view) = world.open_view(cx);
    review_topic(cx, handle, &repository);
    press(cx, handle, "ctrl-alt-j");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    type_text(cx, handle, "Tests only");
    press(cx, handle, "enter");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.starts_with("Applying the filter Tests only"),
            "{summary}"
        );
        assert_eq!(
            listed_paths(window).len(),
            5,
            "every file is listed until it answers"
        );
    })
    .unwrap();

    // The review moves on while the plugin is still working on the old one.
    update_review(
        cx,
        handle,
        &repository,
        LIB_AFTER,
        "fn util() { 5 }\n",
        API_AFTER,
    );
    // The plugin now delivers what it computed for the earlier comparison.
    toggle_view(cx, handle, TOOLS_PLUGIN);
    let dropped = |cx: &mut TestAppContext| {
        cx.update(|cx| view.read(cx).extensions().read(cx).file_filter_dropped())
    };
    assert_eq!(dropped(cx), 1, "the late answer was dropped, not applied");

    // The plugin's answer to the current comparison is the one that applies.
    toggle_view(cx, handle, TOOLS_PLUGIN);
    settle_until(cx, handle, |window| {
        filter_summary(window).is_some_and(|text| text.starts_with("Showing 2 of 5 files"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [API, EXTRA]);
    })
    .unwrap();
    assert_eq!(dropped(cx), 1, "nothing else was dropped");
}

/// Click the body of the example's own view, which releases held answers.
fn toggle_view(cx: &mut TestAppContext, handle: AnyWindowHandle, plugin: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click_at(
            format!("proofread-plugin-view/{plugin}"),
            gpui_kit::point(gpui_kit::px(60.), gpui_kit::px(64.)),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap_or_else(|error| panic!("click the view of {plugin}: {error}"));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

#[gpui_kit::test]
fn two_plugins_each_offer_a_filter_in_one_review_and_each_names_its_own(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let second = Package::second();
    let world = World::new(&[Package::example(), second.clone()], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);

    click(cx, handle, "proofread-file-filter-open");
    cx.update_window(handle, |_, window, _| {
        let choices = picker_labels(window);
        assert_eq!(choices.len(), 5, "{choices:#?}");
        assert_eq!(choices[0], "Filter: All files");
        for provider in [TOOLS_NAME, "Second review tools"] {
            for title in ["Tests only", "Docs only"] {
                let wanted = format!("Filter: {title} · from {provider} (plugin)");
                assert!(choices.contains(&wanted), "{wanted} in {choices:#?}");
            }
        }
    })
    .unwrap();
    click(
        cx,
        handle,
        &format!("proofread-file-filter-choice/{}/tests-only", second.plugin),
    );
    settle_until(cx, handle, |window| filter_summary(window).is_some());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [API, EXTRA]);
        assert!(
            filter_summary(window)
                .unwrap()
                .contains("filter: Tests only (plugin Second review tools)"),
            "{:?}",
            filter_summary(window)
        );
    })
    .unwrap();

    // The other plugin going away does not touch the filter in use; this one
    // going away does.
    disable(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            listed_paths(window),
            [API, EXTRA],
            "the other plugin's filter stays"
        );
    })
    .unwrap();
    disable(cx, handle, second.plugin);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window).len(), 5);
        assert!(
            filter_note(window)
                .unwrap()
                .contains("went away with its plugin Second review tools")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_unapproved_manual_plugin_offers_no_filter_until_it_is_approved(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[], &[Package::example()]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !filter_is_offered(window),
            "nothing of it runs before approval"
        );
        assert!(
            label_of(window, "proofread-files-hint")
                .is_some_and(|hint| !hint.contains("Ctrl+Alt+J"))
        );
    })
    .unwrap();
    press(cx, handle, "ctrl-alt-j");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-picker").is_none(),
            "there is nothing to choose"
        );
    })
    .unwrap();

    approve(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, _| assert!(filter_is_offered(window)))
        .unwrap();
}

#[gpui_kit::test]
fn the_narrow_width_file_picker_offers_the_same_filters_and_counts(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !filter_is_offered(window),
            "the list has no column at this width"
        );
    })
    .unwrap();

    press(cx, handle, "ctrl-g");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let choices = picker_labels(window);
        assert_eq!(
            &choices[..3],
            [
                "Filter: All files",
                "Filter: Tests only · from Example review tools (plugin)",
                "Filter: Docs only · from Example review tools (plugin)",
            ],
            "{choices:#?}"
        );
        assert_eq!(choices.len(), 8, "the filters, then the five files");
    })
    .unwrap();
    click(
        cx,
        handle,
        &format!("proofread-file-filter-choice/{TOOLS_PLUGIN}/tests-only"),
    );
    settle_frames(cx, handle);

    press(cx, handle, "ctrl-g");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let line = label_of(window, "proofread-picker-filter-summary").unwrap_or_default();
        assert!(
            line.starts_with(
                "Showing 2 of 5 files · filter: Tests only (plugin Example review tools)"
            ),
            "{line}"
        );
        assert!(line.contains("Hidden: 3 not reviewed."), "{line}");
        let choices = picker_labels(window);
        assert_eq!(
            choices.len(),
            5,
            "the filters, then only the listed files: {choices:#?}"
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// The title bar at the minimum window width
// ---------------------------------------------------------------------------

/// What the title bar draws that a reader can click or read: its buttons and
/// its words, each with its bounds.
fn titlebar_parts(window: &mut Window) -> Vec<(String, gpui_kit::Bounds<gpui_kit::Pixels>)> {
    let mut parts = Vec::new();
    for role in [Role::Button, Role::Status, Role::Label, Role::Heading] {
        parts.extend(
            window
                .within("proofread-titlebar")
                .find_all_by_role(role)
                .into_iter()
                .filter(|element| element.visible())
                .map(|element| (element.label().unwrap_or("").to_owned(), element.bounds())),
        );
    }
    parts
}

/// Nothing in the title bar is clipped by the window or drawn over another part.
fn assert_titlebar_clean(window: &mut Window, state: &str) {
    let width = window.viewport_size().width;
    let parts = titlebar_parts(window);
    assert!(!parts.is_empty(), "{state}: the title bar has parts");
    for (name, bounds) in &parts {
        assert!(
            bounds.origin.x >= gpui_kit::px(0.) && bounds.right() <= width,
            "{state}: {name:?} is clipped by the window ({:.0}..{:.0} of {:.0})",
            bounds.origin.x.as_f32(),
            bounds.right().as_f32(),
            width.as_f32()
        );
    }
    for (at, (a_name, a)) in parts.iter().enumerate() {
        for (b_name, b) in &parts[at + 1..] {
            let overlap = a.origin.x < b.right()
                && b.origin.x < a.right()
                && a.origin.y < b.bottom()
                && b.origin.y < a.bottom();
            assert!(!overlap, "{state}: {a_name:?} overlaps {b_name:?}");
        }
    }
}

fn open_commands_by_keyboard(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-more-commands");
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
}

fn at_minimum(cx: &mut TestAppContext, handle: AnyWindowHandle, base_font: f32) {
    cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(base_font))
    });
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    settle_frames(cx, handle);
}

#[gpui_kit::test]
fn the_title_bar_holds_at_the_minimum_width_with_no_review_open(cx: &mut TestAppContext) {
    for base_font in [16., 20.] {
        let world = World::bundled();
        let handle = world.open(cx);
        at_minimum(cx, handle, base_font);
        cx.update_window(handle, |_, window, _| {
            assert_titlebar_clean(window, "empty workspace");
            for id in ["proofread-more-commands", "proofread-plugins"] {
                assert!(window.try_find(id).is_some(), "{id} is on the bar");
            }
        })
        .unwrap();

        // By keyboard: the collapsed commands list each task by name and key.
        open_commands_by_keyboard(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let rows = picker_labels(window);
            assert_eq!(
                rows,
                [
                    "Open pull request · Ctrl+Shift+P",
                    "Open sample review",
                    "Compare branches · Ctrl+Shift+D"
                ],
                "{base_font}"
            );
        })
        .unwrap();
        press(cx, handle, "enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-pull-request-address").is_some()
                || window
                    .try_find("proofread-open-pull-request-dialog")
                    .is_some()
                || window
                    .find_all_by_role(Role::TextInput)
                    .iter()
                    .any(|_| true)
        });
        press(cx, handle, "escape");

        // By pointer: the chooser's own rows, and Plugins…, answer a click.
        click(cx, handle, "proofread-more-commands");
        click(cx, handle, "proofread-command/open-sample");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-sample-notice").is_some()
        });
        click(cx, handle, "proofread-plugins");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("plugins-list").is_some(),
                "the sheet opened"
            );
        })
        .unwrap();
        click(cx, handle, "plugins-close");
    }
}

#[gpui_kit::test]
fn the_title_bar_holds_at_the_minimum_width_in_a_local_review(cx: &mut TestAppContext) {
    title_bar_in_a_local_review(cx, 16.);
}

#[gpui_kit::test]
fn the_title_bar_holds_at_the_minimum_width_in_a_local_review_zoomed(cx: &mut TestAppContext) {
    title_bar_in_a_local_review(cx, 20.);
}

fn title_bar_in_a_local_review(cx: &mut TestAppContext, base_font: f32) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    open_repository(cx, handle, &repository);
    at_minimum(cx, handle, base_font);
    cx.update_window(handle, |_, window, _| {
        assert_titlebar_clean(window, "open repository");
    })
    .unwrap();
    click(cx, handle, "proofread-more-commands");
    click(cx, handle, "proofread-command/compare-branches");
    for row in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/heads/topic",
    ] {
        settle_until(cx, handle, |window| window.try_find(row).is_some());
        click(cx, handle, row);
    }
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-review").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_titlebar_clean(window, "local review");
    })
    .unwrap();
    open_commands_by_keyboard(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = picker_labels(window);
        assert!(
            rows.contains(&"Compare branches · Ctrl+Shift+D".to_owned()),
            "{rows:#?}"
        );
        assert!(
            window.try_find("proofread-inspect-ref").is_some(),
            "the breadcrumb's own Inspect ref… stays on the bar"
        );
        assert!(
            rows.contains(&"Check out branch… · Ctrl+Shift+C".to_owned()),
            "{rows:#?}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");
}

#[gpui_kit::test]
fn the_title_bar_holds_at_the_minimum_width_in_a_pull_request(cx: &mut TestAppContext) {
    title_bar_in_a_pull_request(cx, 16.);
}

#[gpui_kit::test]
fn the_title_bar_holds_at_the_minimum_width_in_a_pull_request_zoomed(cx: &mut TestAppContext) {
    title_bar_in_a_pull_request(cx, 20.);
}

fn title_bar_in_a_pull_request(cx: &mut TestAppContext, base_font: f32) {
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    at_minimum(cx, handle, base_font);
    open_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        eprintln!(
            "PARTS {}",
            titlebar_parts(window)
                .iter()
                .map(|(n, b)| format!(
                    "{n:?} [{:.0}..{:.0}]",
                    b.origin.x.as_f32(),
                    b.right().as_f32()
                ))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        assert_titlebar_clean(window, "pull request");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_title_bar_keeps_a_button_for_each_command_in_a_wide_window(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    let wide = gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.));
    cx.simulate_window_resize(handle, wide);
    settle_frames(cx, handle);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, _| {
        assert_titlebar_clean(window, "1366 local review");
        for id in [
            "proofread-open-pull-request",
            "proofread-open-sample",
            "proofread-plugins",
            "proofread-compare-branches",
            "proofread-inspect-ref",
            "proofread-checkout-branch",
        ] {
            assert!(window.try_find(id).is_some(), "{id}");
        }
        assert!(window.try_find("proofread-more-commands").is_none());
    })
    .unwrap();
}
