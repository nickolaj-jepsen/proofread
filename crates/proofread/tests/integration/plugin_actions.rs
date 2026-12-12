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

use crate::support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};
use proofread::{ExtensionSources, StateStore};
use proofread_github_standin::{GitHub, PrFile, PullRequest};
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

/// The docs filter's title in the example, and the longest title a filter may have.
const LONG_TITLE_FROM: &str = "title: \"Docs only\",";
const LONG_TITLE_TO: &str = "title: \"Docs only, with a title of forty chars\",";
const LONG_TITLE: &str = "Docs only, with a title of forty chars";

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
    action_mode: &'static str,
    hold: bool,
    long_title: bool,
}

impl Package {
    /// The example as it is shipped.
    fn example() -> Self {
        Self {
            directory: "review-tools-plugin",
            plugin: TOOLS_PLUGIN,
            name: TOOLS_NAME,
            filter_mode: "normal",
            action_mode: "normal",
            hold: false,
            long_title: false,
        }
    }

    /// The docs filter with the longest title a filter may have.
    fn long_title(mut self) -> Self {
        self.long_title = true;
        self
    }

    fn action_mode(mut self, mode: &'static str) -> Self {
        self.action_mode = mode;
        self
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
            action_mode: "normal",
            hold: false,
            long_title: false,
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
                "const ACTION_MODE = \"normal\";",
                &format!("const ACTION_MODE = \"{}\";", self.action_mode),
            )
            .replace(
                "const HOLD = false;",
                &format!("const HOLD = {};", self.hold),
            );
        let main = if self.long_title {
            main.replace(LONG_TITLE_FROM, LONG_TITLE_TO)
        } else {
            main
        };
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
        Self::with_analyzer(bundled, installed, false)
    }

    /// The same, with the example analyzer shipped as well.
    fn with_analyzer(bundled: &[Package], installed: &[Package], analyzer: bool) -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        copy_directory(&workspace_dir("plugins"), &dir.path().join("bundled"));
        for package in bundled {
            package.install(&dir.path().join("bundled"));
        }
        if analyzer {
            copy_directory(
                &workspace_dir("fixtures/analyzer-plugin"),
                &dir.path().join("bundled/analyzer-plugin"),
            );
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
        let (handle, view) =
            support::open_app(cx, support::Entry::State(self.sources(), Some(store)));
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
                && let Some(label) = support::name(&element)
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
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(repository.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| support::can_compare(window));
}

/// Choose `target` and `feature` and wait for the comparison's files.
fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx)
    })
    .expect("start a comparison");
    for row in [
        format!("proofread-branch-target/refs/heads/{target}"),
        format!("proofread-branch-feature/refs/heads/{feature}"),
    ] {
        settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
        click(cx, handle, &row);
    }
    settle_until(cx, handle, |window| {
        (label_of(window, "proofread-file-indicator").is_some()
            || window.try_find("proofread-narrow-file-picker").is_some())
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
        // Beside the list the bar says "File N of M"; in a narrow window the file
        // picker button says it.
        (window.try_find("proofread-file-indicator").is_some()
            || window.try_find("proofread-narrow-file-picker").is_some())
            && window.try_find("proofread-finding-menu").is_some()
    });
}

fn connect_account(cx: &mut TestAppContext, view: &gpui_kit::Entity<proofread::Proofread>) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| host.connect_forge_account("github", TOKEN))
    })
    .expect("keep the account");
}

/// Show the findings: open the Findings tab, as a reviewer does.
fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

fn draft_rows(window: &Window) -> Vec<String> {
    support::finding_rows(window)
        .into_iter()
        .map(|(_, label)| label)
        .collect()
}

/// The visible list row of the changed file `path`, as a screen reader names
/// it: "Modified: src/lib.rs", with its coverage after a comma.
fn row_of(window: &Window, path: &str) -> Option<ElementSnapshot> {
    // File rows are read off the screen: with another tab showing there are
    // none, and a "no such row" would pass on nothing.
    assert!(
        window.try_find("proofread-findings-tab").is_none()
            && (window.try_find("proofread-file-list").is_some()
                || window.try_find("proofread-file-name-filter").is_some()),
        "the Files tab must be showing to read its rows"
    );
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

fn total(window: &Window) -> Option<String> {
    assert!(
        window.try_find("proofread-findings-tab").is_none(),
        "the Files tab must be showing to read its coverage total"
    );
    label_of(window, "proofread-files-coverage")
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
    support::findings_tab_label(window).unwrap_or_default()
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
    support::run_command_via(cx, handle, "Plugins");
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

/// Open the filter chooser from the palette and choose by typing its name.
fn choose_filter_by_keyboard(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    support::show_files(cx, handle);
    support::run_command_via(cx, handle, "Filter the changed files");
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
                .is_some_and(|name| name.starts_with("Show: all.") && name.contains("Now: All files")),
            "the list's header offers the filter control, reading `Show: all` and named with what it shows now"
        );
        assert_eq!(total(window).as_deref(), None);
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
            None,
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
                .is_some_and(|name| name.starts_with("Show: Docs only")
                    && name.contains("Docs only · from Example review tools (plugin)")),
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

/// A filter chosen on a pull request belongs to that review: the branch chosen
/// from the review picker afterwards lists every one of its files.
///
/// The filter is per review, not per window or per repository, so leaving a pull
/// request for a branch row must start the branch with no filter at all. The
/// negative assertion alone would also pass if no filter had ever been on, so
/// the pull request's filter is applied and seen first.
#[gpui_kit::test]
fn a_pull_request_filter_does_not_follow_the_other_branch_chosen_after_it(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    open_repository(cx, handle, &repository);
    connect_account(cx, &view);
    open_pull_request(cx, handle);

    click(cx, handle, "proofread-file-filter-open");
    click(
        cx,
        handle,
        &format!("proofread-file-filter-choice/{TOOLS_PLUGIN}/docs-only"),
    );
    settle_until(cx, handle, |window| {
        filter_summary(window).is_some_and(|text| text.starts_with("Showing 1 of 5 files"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            listed_paths(window),
            [DOCS],
            "the pull request's filter is on"
        );
    })
    .unwrap();

    // The repository's other branches are listed wherever the reviewer is: the
    // one chosen here has no review of its own yet.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-branch-choice/refs/heads/topic")
                .is_some(),
            "the other branches are offered"
        );
        window.click("proofread-branch-choice/refs/heads/topic", cx);
    })
    .expect("choose the other branch");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-review").is_some()
            && window.try_find("proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            listed_paths(window),
            [DOCS, LIB, UTIL, API, EXTRA],
            "the branch lists every one of its files"
        );
        assert!(
            filter_summary(window).is_none(),
            "the pull request's filter did not follow the branch"
        );
        assert!(
            label_of(window, "proofread-file-filter-open")
                .is_some_and(|name| name.starts_with("Show: all.")),
            "the control is back to every file"
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "choosing a filter and a branch sends nothing to GitHub"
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
        assert_eq!(total(window).as_deref(), Some("2 of 5 reviewed · 2 by you"));
        let summary = filter_summary(window).unwrap();
        assert!(
            summary.contains("Showing 2 of 5 files") && summary.contains("Hidden: 3 not reviewed."),
            "{summary}"
        );
    })
    .unwrap();
}

fn write_comparison_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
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
        assert_eq!(total(window).as_deref(), Some("1 of 5 reviewed · 1 by you"));
        assert!(
            draft_count(window).contains("Findings · 1"),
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

    support::run_command_via(cx, handle, "Filter the changed files");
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
fn a_filter_answering_with_an_action_shape_is_refused_and_every_file_stays(
    cx: &mut TestAppContext,
) {
    // The filter's own decoder refuses a finding action's answer: the list is
    // not narrowed and nothing an action could ask for is applied.
    a_bad_filter_leaves_every_file_and_the_draft_alone(cx, "action", "unknown field `effect`");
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
        assert!(draft_count(window).contains("Findings · 1"));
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
    support::run_command_via(cx, handle, "Filter the changed files");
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
    })
    .unwrap();
    // The palette lists the command and says why it cannot run, and there is
    // nothing to choose from.
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::command_label(window, cx, "Filter the changed files", "filter-files")
                .as_deref(),
            Some(
                "Filter the changed files… · Unavailable: No loaded plugin provides a file filter."
            )
        );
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
        tab_to(window, cx, "proofread-commands");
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
            assert!(
                window.try_find("proofread-commands").is_some(),
                "the palette control is on the bar"
            );
            assert!(
                window.try_find("proofread-plugins").is_none(),
                "the plugin sheet is a command, not a button"
            );
        })
        .unwrap();

        // By keyboard: the palette lists each task by name and key.
        open_commands_by_keyboard(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.input("pull request", cx);
            window.render_frame(cx);
            assert_eq!(
                picker_labels(window),
                ["Review pull request… · Ctrl+Shift+P"],
                "{base_font}"
            );
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-pull-request-open").is_some()
        });
        press(cx, handle, "escape");

        // By pointer: the palette's own rows answer a click.
        click(cx, handle, "proofread-commands");
        cx.update_window(handle, |_, window, cx| {
            window.input("sample", cx);
            window.render_frame(cx);
        })
        .unwrap();
        click(cx, handle, "proofread-command/open-sample");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-sample-notice").is_some()
        });
        support::run_command_via(cx, handle, "Plugins");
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
    click(cx, handle, "proofread-commands");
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
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::command_label(window, cx, "compare", "compare-branches").as_deref(),
            Some("Compare branches… · Ctrl+Shift+D")
        );
        assert!(
            window.try_find("proofread-inspect-ref").is_none(),
            "the sidebar chooses what history shows, so Inspect ref… is not on the bar"
        );
        assert_eq!(
            support::command_label(window, cx, "check out", "check-out-branch").as_deref(),
            Some("Check out branch… · Ctrl+Shift+C")
        );
    })
    .unwrap();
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
fn the_title_bar_has_no_command_buttons_in_a_wide_window(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    let wide = gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.));
    cx.simulate_window_resize(handle, wide);
    settle_frames(cx, handle);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, _| {
        assert_titlebar_clean(window, "1366 local review");
        // Wide or narrow, the bar holds the palette control and nothing that
        // starts a command by itself.
        assert!(window.find("proofread-commands").visible());
        for id in [
            "proofread-open-pull-request",
            "proofread-open-sample",
            "proofread-plugins",
            "proofread-compare-branches",
            "proofread-checkout-branch",
            "proofread-more-commands",
        ] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
    })
    .unwrap();
    // The two starting actions are the review picker's, in the title bar.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        assert!(window.find("proofread-review-start/pull-request").visible());
        assert!(window.find("proofread-review-start/branches").visible());
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Finding actions
// ---------------------------------------------------------------------------

const ANALYZER: &str = "example-analyzer";

/// The identity of the finding whose row in the Findings tab holds `words`, or
/// whose card on screen does where the tab is not.
fn finding_with(window: &Window, words: &str) -> String {
    support::finding_rows(window)
        .into_iter()
        .find(|(_, label)| label.contains(words))
        .map(|(id, _)| id)
        .or_else(|| {
            window
                .find_all_by_role(Role::Group)
                .into_iter()
                .filter(|card| card.label().is_some_and(|label| label.contains(words)))
                .find_map(|card| {
                    card.path()
                        .last()
                        .map(ToString::to_string)
                        .and_then(|id| id.strip_prefix("proofread-finding/").map(str::to_owned))
                })
        })
        .unwrap_or_else(|| {
            panic!(
                "a row of the Findings tab holding {words:?}: {:#?}",
                visible_labels(window)
            )
        })
}

/// What a finding action is called in the menu of a card: its name and where it
/// comes from.
fn menu_entry(title: &str) -> String {
    format!("{title} \u{b7} from {TOOLS_NAME} (plugin)")
}

/// Open the menu on a finding's card, as a reviewer does with the pointer.
fn open_card_menu(window: &mut Window, cx: &mut gpui_kit::App, id: &str) {
    window.render_frame(cx);
    window.click(format!("proofread-finding-more/{id}"), cx);
    window.render_frame(cx);
}

/// Whether the open card menu offers an entry named `label`.
fn menu_offers(window: &Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|entry| entry.visible())
}

/// Choose the entry `label` of the open card menu with the pointer.
fn choose_menu_entry(window: &mut Window, cx: &mut gpui_kit::App, label: &str) {
    let entry = window
        .find_all_by_label(label)
        .into_iter()
        .find(|entry| entry.visible())
        .unwrap_or_else(|| panic!("a menu entry named {label}: {:#?}", visible_labels(window)));
    let center = entry.bounds().center();
    window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
    window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    window.render_frame(cx);
}

/// Run an action on a finding the way a reviewer does: the Findings tab brings
/// the finding's card into view, and the menu on the card names the action with
/// its provider.
fn run_card_action(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str, title: &str) {
    show_draft(cx, handle);
    click(cx, handle, &format!("proofread-finding-row/{id}"));
    cx.update_window(handle, |_, window, cx| {
        open_card_menu(window, cx, id);
        choose_menu_entry(window, cx, &menu_entry(title));
    })
    .expect("run the action from the card's menu");
}

/// Tick or untick a finding in the handoff, with Finish review opened on that
/// side and closed again.
fn toggle_handoff_tick(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window
            .try_find(format!("proofread-finish-handoff-tick/{id}"))
            .is_some()
    });
    click(cx, handle, &format!("proofread-finish-handoff-tick/{id}"));
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
}

/// Whether a finding is ticked for GitHub and for the handoff, as Finish review
/// shows it, opened to look and closed again.
fn selection_of(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> (bool, bool) {
    begin_submission(cx, handle);
    let github = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-tick/{id}"))
                .and_then(|tick| tick.checked())
                == Some(true)
        })
        .unwrap();
    let handoff = handoff_ticked(cx, handle, id) == Some(true);
    (github, handoff)
}

/// Whether the handoff has the finding ticked, with Finish review opened to look
/// and closed again.
fn handoff_ticked(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> Option<bool> {
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    let ticked = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-handoff-tick/{id}"))
                .and_then(|tick| tick.checked())
        })
        .unwrap();
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    ticked
}

/// Write a private finding on the file on show, and show the draft.
fn write_file_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) -> String {
    press(cx, handle, "shift-c");
    type_text(cx, handle, words);
    press(cx, handle, "ctrl-enter");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| finding_with(window, words))
        .unwrap()
}

fn editor_text(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
        .and_then(|input| input.value().map(str::to_owned))
}

fn notice_of(window: &Window) -> Option<String> {
    label_of(window, "proofread-finding-notice")
}

fn draft_row_with(window: &Window, words: &str) -> String {
    draft_rows(window)
        .into_iter()
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a draft row holding {words:?}: {:#?}", draft_rows(window)))
}

#[gpui_kit::test]
fn a_finding_action_is_listed_by_name_and_provider_on_the_card_and_the_chooser(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    cx.update_window(handle, |_, window, cx| {
        // On the card, the actions are in its menu, each named with its provider.
        open_card_menu(window, cx, &id);
        assert!(
            menu_offers(window, "Remove"),
            "{:#?}",
            visible_labels(window)
        );
        for title in ["Mark as nit", "Copy as TODO"] {
            assert!(
                menu_offers(window, &menu_entry(title)),
                "{title}: {:#?}",
                visible_labels(window)
            );
        }
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();

    // Where the other review commands are: a chooser opened from the palette.
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Run a plugin's action on a finding");
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let rows = picker_labels(window);
        assert_eq!(rows.len(), 2, "{rows:#?}");
        assert!(
            rows[0].starts_with(&format!("Mark as nit · from {TOOLS_NAME} (plugin) · on ")),
            "{rows:#?}"
        );
        assert!(rows[0].ends_with("Rename this module."), "{rows:#?}");
        assert!(
            rows[1].starts_with(&format!("Copy as TODO · from {TOOLS_NAME} (plugin) · on ")),
            "{rows:#?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_unapproved_manual_plugin_offers_no_finding_action_until_it_is_approved(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[], &[Package::example()]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "A finding.");
    cx.update_window(handle, |_, window, cx| {
        open_card_menu(window, cx, &id);
        assert!(menu_offers(window, "Remove"));
        assert!(!menu_offers(window, &menu_entry("Mark as nit")));
        window.press("escape", cx);
        window.render_frame(cx);
        let row = support::command_label(window, cx, "action on a finding", "finding-action")
            .expect("the palette lists the command");
        assert!(
            row.contains("No loaded plugin provides a finding action."),
            "the palette says why it cannot run: {row}"
        );
    })
    .unwrap();
    approve(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, cx| {
        open_card_menu(window, cx, &id);
        assert!(menu_offers(window, &menu_entry("Mark as nit")));
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn suggesting_text_is_invoked_by_keyboard_cancel_changes_nothing_and_save_edits_the_finding(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    // Tall enough for the composer under the finding's file header.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
    );
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();

    // Tab reaches the card's menu button, Enter opens it, and its entry runs
    // the action.
    let button = format!("proofread-finding-more/{id}");
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, &button);
        window.press("enter", cx);
        window.render_frame(cx);
        choose_menu_entry(window, cx, &menu_entry("Mark as nit"));
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            editor_text(window).as_deref(),
            Some("nit: Rename this module.")
        );
        let banner = label_of(window, "proofread-composer-suggestion").unwrap();
        assert!(
            banner.starts_with(&format!("Suggested by Mark as nit (plugin {TOOLS_NAME}).")),
            "{banner}"
        );
        assert!(
            banner.contains("Nothing changes until you save"),
            "{banner}"
        );
    })
    .unwrap();
    assert_eq!(
        world.draft_text(),
        before,
        "the suggestion changed nothing yet"
    );

    // Discard: still nothing.
    click(cx, handle, "proofread-composer-discard");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-composer").is_none());
        assert!(
            draft_rows(window)
                .iter()
                .any(|row| row.contains("Rename this module.")),
            "{:#?}",
            visible_labels(window)
        );
        assert!(!draft_rows(window).iter().any(|row| row.contains("nit: ")));
    })
    .unwrap();
    assert_eq!(world.draft_text(), before, "discarding changed nothing");

    // From the draft row, and saved: an ordinary edit of the reviewer's own words.
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        draft_rows(window)
            .iter()
            .any(|row| row.contains("nit: Rename this module."))
    });
    let after = world.draft_text();
    assert!(after.contains("nit: Rename this module."), "{after}");
    assert!(
        !after.contains("\"origin\""),
        "the reviewer's own finding: {after}"
    );
}

#[gpui_kit::test]
fn saving_a_suggestion_on_an_analyzers_finding_makes_it_edited_by_you(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::with_analyzer(&[Package::example()], &[], true);
    let handle = world.open(cx);
    // Tall enough for the composer under the finding's file header.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
    );
    review_topic(cx, handle, &repository);
    support::run_command_via(cx, handle, "run an analyzer");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-analyzers").is_some()
    });
    click(cx, handle, &format!("proofread-analyzer-run/{ANALYZER}"));
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-analyzer-status")
            .is_some_and(|text| text.contains("added 3 findings"))
    });
    show_draft(cx, handle);
    let id = cx
        .update_window(handle, |_, window, _| {
            finding_with(window, "still has a FIXME")
        })
        .unwrap();

    run_card_action(cx, handle, &id, "Mark as nit");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            editor_text(window).as_deref(),
            Some("nit: docs/guide.md still has a FIXME.")
        );
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        draft_rows(window)
            .iter()
            .any(|row| row.contains("nit: docs/guide.md still has a FIXME."))
    });
    cx.update_window(handle, |_, window, _| {
        let row = draft_row_with(window, "nit: docs/guide.md still has a FIXME.");
        assert!(
            row.starts_with("Finding from Example analyzer (plugin, run 1)"),
            "{row}"
        );
        assert!(
            row.contains("Edited by you since Example analyzer's run 1"),
            "{row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn copying_text_reaches_the_clipboard_names_the_action_and_changes_nothing_else(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("untouched".into())));

    cx.update_window(handle, |_, window, cx| {
        open_card_menu(window, cx, &id);
        choose_menu_entry(window, cx, &menu_entry("Copy as TODO"));
    })
    .unwrap();
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.starts_with("Copied the text from"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            notice_of(window).as_deref(),
            Some(
                "Copied the text from Copy as TODO (plugin Example review tools) to the \
                 clipboard. The finding was not changed."
            )
        );
        assert!(window.try_find("proofread-composer").is_none());
    })
    .unwrap();
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("TODO(docs/guide.md): Rename this module.")
    );
    assert_eq!(world.draft_text(), before, "the draft is byte-identical");
}

#[gpui_kit::test]
fn a_failing_action_says_so_and_changes_nothing(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().action_mode("throw")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.contains("did not work"))
    });
    cx.update_window(handle, |_, window, _| {
        let notice = notice_of(window).unwrap();
        assert!(
            notice.starts_with(&format!("Mark as nit (plugin {TOOLS_NAME}) did not work:")),
            "{notice}"
        );
        assert!(notice.contains("the action broke"), "{notice}");
        assert!(notice.ends_with("Nothing was changed."), "{notice}");
        assert!(window.try_find("proofread-composer").is_none());
    })
    .unwrap();
    assert_eq!(world.draft_text(), before);
}

#[gpui_kit::test]
fn an_action_answering_with_a_filter_shape_is_refused_and_the_draft_is_unchanged(
    cx: &mut TestAppContext,
) {
    // The action's own decoder refuses a file filter's answer: no effect is
    // applied and the finding keeps its words.
    let repository = Repository::new();
    let world = World::new(&[Package::example().action_mode("schema")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.contains("did not work"))
    });
    cx.update_window(handle, |_, window, _| {
        let notice = notice_of(window).unwrap();
        assert!(
            notice.starts_with(&format!("Mark as nit (plugin {TOOLS_NAME}) did not work:")),
            "{notice}"
        );
        assert!(notice.contains("unknown field `keep`"), "{notice}");
        assert!(notice.ends_with("Nothing was changed."), "{notice}");
        assert!(window.try_find("proofread-composer").is_none());
    })
    .unwrap();
    assert_eq!(world.draft_text(), before, "the draft is byte-identical");
}

#[gpui_kit::test]
fn an_effect_outside_the_closed_set_is_refused_and_nothing_is_selected_or_changed(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().action_mode("select")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();
    run_card_action(cx, handle, &id, "Copy as TODO");
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.contains("did not work"))
    });
    cx.update_window(handle, |_, window, _| {
        let notice = notice_of(window).unwrap();
        assert!(
            notice.contains("`select-for-github` is not an effect of this contract"),
            "{notice}"
        );
        assert!(
            notice.contains("the effects are `suggest-text` and `copy-text`"),
            "{notice}"
        );
    })
    .unwrap();
    assert_eq!(
        handoff_ticked(cx, handle, &id),
        Some(true),
        "the selection is as it was"
    );
    assert_eq!(world.draft_text(), before, "no selection changed");
}

#[gpui_kit::test]
fn an_answer_for_a_finding_that_changed_meanwhile_is_dropped_and_says_so(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().held()], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_frames(cx, handle);

    // The reviewer edits the finding while the plugin is still working.
    click(cx, handle, &format!("proofread-finding-edit/{id}"));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input("Rename it differently.", cx);
        window.press("ctrl-enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        draft_rows(window)
            .iter()
            .any(|row| row.contains("Rename it differently."))
    });
    let after_edit = world.draft_text();

    // The plugin answers now, for the words it was asked about.
    toggle_view(cx, handle, TOOLS_PLUGIN);
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.contains("its answer was dropped"))
    });
    cx.update_window(handle, |_, window, _| {
        let notice = notice_of(window).unwrap();
        assert!(notice.contains("the finding's words changed"), "{notice}");
        assert!(notice.ends_with("Nothing was changed."), "{notice}");
        assert!(window.try_find("proofread-composer").is_none());
    })
    .unwrap();
    assert_eq!(world.draft_text(), after_edit);
}

#[gpui_kit::test]
fn disabling_the_plugin_while_an_action_is_pending_drops_it_and_keeps_the_draft(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().held()], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let id = write_file_finding(cx, handle, "Rename this module.");
    let before = world.draft_text();
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_frames(cx, handle);

    disable(cx, handle, TOOLS_PLUGIN);
    cx.update_window(handle, |_, window, _| {
        let notice = notice_of(window).unwrap_or_default();
        assert!(
            notice.contains("its plugin was disabled or unloaded before it answered"),
            "{notice}"
        );
        assert!(window.try_find("proofread-composer").is_none());
    })
    .unwrap();
    assert_eq!(world.draft_text(), before, "the draft is byte-identical");
}

// ---------------------------------------------------------------------------
// Plugins do not replace the core's controls
// ---------------------------------------------------------------------------

const NEWER_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const REVIEWS_PATH: &str = "/repos/octo/proofread/pulls/12/reviews";

fn begin_submission(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
}

fn look_again(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..12 {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn publication_text(world: &World) -> String {
    world
        .files_in("publications")
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect()
}

#[gpui_kit::test]
fn with_the_example_loaded_the_core_still_owns_privacy_revisions_and_sharing(
    cx: &mut TestAppContext,
) {
    // Sending a review waits for the service on a thread of its own, which
    // wakes this window's task; the test scheduler accepts a wake from another
    // thread once parking is allowed, as for any test that mixes in real I/O.
    cx.executor().allow_parking();
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);
    let id = write_file_finding(cx, handle, "Rename this module.");
    choose_filter_by_keyboard(cx, handle, "Docs only");
    assert_eq!(
        selection_of(cx, handle, &id),
        (true, true),
        "in both selections"
    );

    // Using the plugin's actions changes no selection and sends nothing.
    run_card_action(cx, handle, &id, "Copy as TODO");
    settle_until(cx, handle, |window| {
        notice_of(window).is_some_and(|text| text.starts_with("Copied the text from"))
    });
    assert_eq!(
        selection_of(cx, handle, &id),
        (true, true),
        "still private, and in both selections as before"
    );
    support::show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS], "the filter is still on");
    })
    .unwrap();
    assert!(github.writes().is_empty());

    // The reviewer's own controls still decide what is shared: leaving the
    // finding out of the handoff is theirs to do, and leaves GitHub's alone.
    toggle_handoff_tick(cx, handle, &id);
    assert_eq!(selection_of(cx, handle, &id), (true, false));
    begin_submission(cx, handle);
    press(cx, handle, "ctrl-shift-enter");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-ready").is_none(),
            "a request needs the verdict first"
        );
        assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
    })
    .unwrap();
    assert!(github.writes().is_empty(), "the chord sent nothing");
    click(cx, handle, "proofread-finish-verdict/comment");
    cx.update_window(handle, |_, window, cx| {
        support::focus_finish_summary(window, cx)
    })
    .unwrap();
    type_text(cx, handle, "Looks mostly fine.");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    assert!(
        github.writes().is_empty(),
        "a prepared request sends nothing: {:?}",
        github.writes()
    );
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    assert_eq!(github.review_posts().len(), 1, "{:?}", github.writes());
    assert_eq!(github.review_posts()[0].target, REVIEWS_PATH);
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });

    // A suggestion saved on a finding that was sent edits the working copy only.
    let published = publication_text(&world);
    assert!(published.contains("Rename this module."), "{published}");
    run_card_action(cx, handle, &id, "Mark as nit");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        draft_rows(window)
            .iter()
            .any(|row| row.contains("nit: Rename this module."))
    });
    assert_eq!(
        publication_text(&world),
        published,
        "the published copy is unchanged"
    );
    assert_eq!(github.review_posts().len(), 1, "nothing was sent again");

    // The handoff is still copied or saved only when the reviewer says so.
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("sentinel".into())));
    toggle_handoff_tick(cx, handle, &id);
    assert_eq!(
        selection_of(cx, handle, &id),
        (false, true),
        "put back for the handoff"
    );
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-copy").is_some()
    });
    let clipboard = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };
    assert_eq!(
        clipboard(cx).as_deref(),
        Some("sentinel"),
        "opening the handoff copies nothing"
    );
    settle_until(cx, handle, |window| {
        window.find("proofread-finish-handoff-copy").disabled() != Some(true)
    });
    click(cx, handle, "proofread-finish-handoff-copy");
    settle_frames(cx, handle);
    assert!(
        clipboard(cx).is_some_and(|text| text.contains("nit: Rename this module.")),
        "{:?}",
        clipboard(cx)
    );
    press(cx, handle, "escape");

    // A new revision is announced by the core with the filter on, and Update
    // review applies it.
    let mut pushed = pull_request();
    pushed.head_sha = NEWER_HEAD_SHA;
    pushed.files[1].new = Some("fn zero() {}\nfn one() {}\n// TODO: handle errors\n");
    github.advance(pushed);
    look_again(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-revision-notice").is_some()
    });
    support::show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            listed_paths(window),
            [DOCS],
            "the filter did not hide the notice"
        );
        assert!(filter_summary(window).is_some());
    })
    .unwrap();
    press(cx, handle, "ctrl-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });
    settle_until(cx, handle, |window| {
        filter_summary(window).is_some_and(|text| text.contains("1 changed in the update"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS]);
    })
    .unwrap();
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(draft_row_with(window, "nit: Rename this module.").contains("Rename this module."));
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn assert_inside(window: &mut Window, id: &str, container: &str, why: &str) {
    let inner = window.find(id.to_owned()).bounds();
    let outer = window.find(container.to_owned()).bounds();
    assert!(
        inner.origin.x >= outer.origin.x - gpui_kit::px(1.)
            && inner.right() <= outer.right() + gpui_kit::px(1.),
        "{why}: {id} {inner:?} is outside {container} {outer:?}"
    );
}

#[gpui_kit::test]
fn the_plugin_controls_fit_at_1366_by_768_and_keep_the_diff_most_of_the_window(
    cx: &mut TestAppContext,
) {
    assert_that_plugin_controls_fit(
        cx,
        Some(gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.))),
    );
}

#[gpui_kit::test]
fn the_plugin_controls_fit_at_the_minimum_width(cx: &mut TestAppContext) {
    assert_that_plugin_controls_fit(cx, None);
}

/// `None` is the minimum window.
fn assert_that_plugin_controls_fit(
    cx: &mut TestAppContext,
    size: Option<gpui_kit::Size<gpui_kit::Pixels>>,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().long_title()], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let size = size.unwrap_or_else(|| cx.update(|cx| proofread::min_window_size(cx)));
    cx.simulate_window_resize(handle, size);
    settle_frames(cx, handle);
    let wide = size.width >= gpui_kit::px(864.);
    let id = write_file_finding(cx, handle, "Rename this module.");
    if wide {
        // A long name: the control shortens what it says, the full name stays in
        // its accessible name, and the summary wraps rather than overflowing.
        support::show_files(cx, handle);
        support::run_command_via(cx, handle, "Filter the changed files");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-picker").is_some()
        });
        type_text(cx, handle, "Docs only");
        press(cx, handle, "enter");
        settle_until(cx, handle, |window| filter_summary(window).is_some());
    }
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let viewport = window.viewport_size();
        let diff = window.find("proofread-main-area").bounds();
        let region = window.find("proofread-comparison-region").bounds();
        if wide {
            assert!(
                diff.size.height * 2. >= viewport.height - gpui_kit::px(40.),
                "the diff pane keeps at least half the window: {diff:?} in {viewport:?}"
            );
            assert!(region.size.height >= gpui_kit::px(180.), "{region:?}");
            for part in [
                "proofread-file-filter-open",
                "proofread-file-filter-clear",
                "proofread-file-filter-summary",
            ] {
                assert_inside(
                    window,
                    part,
                    "proofread-list-column",
                    "the file list's own header",
                );
            }
            let name = label_of(window, "proofread-file-filter-open").unwrap();
            assert!(
                name.contains(LONG_TITLE),
                "the full name stays in the accessible name: {name}"
            );
            let summary = filter_summary(window).unwrap();
            assert!(summary.contains(LONG_TITLE), "{summary}");
        }
        // The finding's menu button sits inside the card and stays on screen.
        let button = format!("proofread-finding-more/{id}");
        let bounds = window.find(button.clone()).bounds();
        assert!(
            bounds.origin.x >= gpui_kit::px(0.) && bounds.right() <= viewport.width,
            "{button} {bounds:?} in {viewport:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_filter_control_and_show_all_are_reachable_by_tab_and_pressed_with_enter(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-file-filter-open");
        assert_eq!(
            window.find("proofread-file-filter-open").focused(),
            Some(true),
            "the control shows focus"
        );
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_some()
    });
    type_text(cx, handle, "Docs only");
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| filter_summary(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-file-filter-clear");
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(listed_paths(window), [DOCS, LIB, UTIL, API, EXTRA]);
        assert!(filter_summary(window).is_none());
    })
    .unwrap();
}
