//! UI integration tests: a trusted analyzer contributes to a review in the
//! background.
//!
//! Every test drives the production Proofread window as a reviewer does, with
//! the real example analyzer package (`fixtures/analyzer-plugin`) loaded by the
//! real host, a real temporary repository for local review, and a controlled
//! local endpoint in place of GitHub. What is asserted is what the reviewer
//! sees and presses, what is persisted after a restart, and what the endpoint
//! received. Nothing here reaches github.com.
//!
//! The example analyzer answers at once unless its own "Hold answers" button
//! was pressed: that is how a test makes a result late, with only what a real
//! plugin could do (wait for its own work), and then moves the review before
//! pressing "Answer now".

use crate::support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window};
use proofread::{ExtensionSources, StateStore};
use proofread_github_standin::{GitHub, PrFile, PullRequest};
use tempfile::TempDir;

const ANALYZER_PLUGIN: &str = "dev.proofread.fixture.analyzer";
const ANALYZER: &str = "example-analyzer";
const TITLE: &str = "Example analyzer";

const LIB_BEFORE: &str = "fn one() {}\nfn two() {}\n";
const LIB_AFTER: &str = "fn one() {}\n// TODO: handle errors\nfn two() {}\n";
const GUIDE: &str = "# Guide\nFIXME: write this\n";

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";

// ---------------------------------------------------------------------------
// The repository, the packages and the window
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

/// What `topic` holds; `lib` and `util` vary between commits.
fn topic_files<'a>(lib: &'a str, util: &'a str) -> Vec<(&'a str, &'a [u8])> {
    vec![
        ("src/lib.rs", lib.as_bytes()),
        ("src/util.rs", util.as_bytes()),
        ("src/clean.rs", b"fn clean() {}\n"),
        ("docs/guide.md", GUIDE.as_bytes()),
        ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
    ]
}

/// ```text
/// root --- main
///      \-- topic (a TODO in src/lib.rs, a FIXME in docs/guide.md, two clean
///                 files, and a binary file)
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
                ("src/lib.rs", LIB_BEFORE.as_bytes()),
                ("src/util.rs", b"fn util() {}\n"),
                ("assets/logo.bin", &[0, 1, 2, 3, 255]),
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
        let topic_tree = tree(&repository, &topic_files(LIB_AFTER, "fn util() { 1 }\n"));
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
        // Another feature from the same root: another review of the same target.
        let extra_tree = tree(
            &repository,
            &[
                ("src/lib.rs", LIB_BEFORE.as_bytes()),
                ("src/util.rs", b"fn util() {}\n"),
                ("src/extra.rs", b"fn extra() {}\n"),
                ("assets/logo.bin", &[0, 1, 2, 3, 255]),
            ],
        );
        repository
            .commit(
                Some("refs/heads/extra"),
                &signature,
                &signature,
                "Propose something else",
                &extra_tree,
                &[&root_commit],
            )
            .expect("the extra commit");
        drop((root_commit, root_tree, topic_tree, extra_tree));
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Commit on `topic`, on top of what it has, as an author pushing.
    fn advance(&self, message: &str, lib: &str, util: &str) {
        let repository = git2::Repository::open(self.path()).expect("the repository");
        let parent = repository
            .find_reference("refs/heads/topic")
            .and_then(|reference| reference.peel_to_commit())
            .expect("the topic tip");
        let tree = tree(&repository, &topic_files(lib, util));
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

/// One copy of the example analyzer package, changed to be another plugin or to
/// behave another way.
#[derive(Clone)]
struct Package {
    /// The directory the package is installed in.
    directory: &'static str,
    plugin: &'static str,
    analyzer: &'static str,
    title: &'static str,
    mode: &'static str,
}

impl Package {
    /// The example as it is shipped.
    fn example() -> Self {
        Self {
            directory: "analyzer-plugin",
            plugin: ANALYZER_PLUGIN,
            analyzer: ANALYZER,
            title: TITLE,
            mode: "normal",
        }
    }

    fn mode(mut self, mode: &'static str) -> Self {
        self.mode = mode;
        self
    }

    /// Another plugin with another analyzer, from the same source.
    fn second(mode: &'static str) -> Self {
        Self {
            directory: "second-analyzer",
            plugin: "dev.proofread.fixture.second-analyzer",
            analyzer: "second-analyzer",
            title: "Second analyzer",
            mode,
        }
    }

    /// A third plugin, from the same source.
    fn renamed(mut self) -> Self {
        self.directory = "third-analyzer";
        self.plugin = "dev.proofread.fixture.third-analyzer";
        self.analyzer = "third-analyzer";
        self.title = "Third analyzer";
        self
    }

    fn install(&self, into: &Path) {
        let target = into.join(self.directory);
        copy_directory(&workspace_dir("fixtures/analyzer-plugin"), &target);
        let manifest = std::fs::read_to_string(target.join("gpui-shell.json")).unwrap();
        let manifest = manifest
            .replace(ANALYZER_PLUGIN, self.plugin)
            .replace("\"Example analyzer\"", &format!("\"{}\"", self.title));
        std::fs::write(target.join("gpui-shell.json"), manifest).unwrap();
        let main = std::fs::read_to_string(target.join("main.js")).unwrap();
        let main = main
            .replace(
                &format!("const ANALYZER = \"{ANALYZER}\";"),
                &format!("const ANALYZER = \"{}\";", self.analyzer),
            )
            .replace(
                &format!("const TITLE = \"{TITLE}\";"),
                &format!("const TITLE = \"{}\";", self.title),
            )
            .replace(
                "const MODE = \"normal\";",
                &format!("const MODE = \"{}\";", self.mode),
            );
        assert!(main.contains(self.analyzer) && main.contains(self.mode));
        std::fs::write(target.join("main.js"), main).unwrap();
    }
}

/// The application's own directories, which outlive a window: its state, the
/// bundled plugins (the real ones, and any analyzer packages shipped with it)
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

    /// The example analyzer, shipped with the application.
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

    /// Write the reviewer's preferences document, as they do by hand: the next
    /// window opened on this world reads the coverage mode from it.
    fn prefer(&self, mode: &str) {
        let directory = self.dir.path().join("state");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("preferences.json"),
            format!("{{\"version\": 1, \"coverage\": \"{mode}\"}}"),
        )
        .unwrap();
    }

    /// A restart on the same state, reviewing `topic` into `main` again.
    fn restart(&self, cx: &mut TestAppContext) -> (TestAppContext, AnyWindowHandle) {
        let mut restarted = cx.new_app();
        let reopened = self.open(&mut restarted);
        settle_until(&mut restarted, reopened, |window| {
            support::can_compare(window)
        });
        compare(&mut restarted, reopened, "main", "topic");
        (restarted, reopened)
    }

    fn open_view(
        &self,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, gpui_kit::Entity<proofread::Proofread>) {
        cx.update(proofread::init);
        let store = StateStore::at(self.dir.path().join("state/workspace.json"));
        let (handle, view) =
            support::open_app(cx, support::Entry::State(self.sources(), Some(store)));
        // Tall enough for the bar above the diff to wrap and the diff to keep
        // room for its lines.
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1600.)),
        );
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

/// Open the analyzers as a reviewer does: the palette's Run an analyzer…, which
/// opens the Plugin runs view of the list column.
fn open_analyzers(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    support::run_command_via(cx, handle, "run an analyzer");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-analyzers").is_some()
    });
    // In a window with no list column the view is over the diff, in the Kit's
    // sheet, which slides in.
    let over_the_diff = cx
        .update_window(handle, |_, window, _| {
            window.try_find("sheet-content").is_some()
        })
        .unwrap();
    if over_the_diff {
        slide_in(cx, handle);
    }
}

/// Run `analyzer` as a reviewer does: open the view and press its Run.
fn run(cx: &mut TestAppContext, handle: AnyWindowHandle, analyzer: &str) {
    open_analyzers(cx, handle);
    click(cx, handle, &format!("proofread-analyzer-run/{analyzer}"));
}

fn status(window: &Window) -> Option<String> {
    label_of(window, "proofread-analyzer-status")
}

thread_local! {
    /// Whether the test last asked for the Findings tab (`show_draft`) and not
    /// the Files tab (`show_files`). The Plugin runs view shares the list column
    /// with both, so a look at the status line returns to the one chosen.
    static FINDINGS_CHOSEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Return from the Plugin runs view to the tab the test last chose.
fn back_to_chosen_tab(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    if FINDINGS_CHOSEN.get() {
        show_draft(cx, handle);
    } else {
        show_files(cx, handle);
    }
}

/// What the view's line says, read as a reviewer does: open the Plugin runs
/// view, look, and return to the tab that was chosen before.
fn status_line(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
    support::run_command_via(cx, handle, "plugin runs");
    settle_frames(cx, handle);
    let said = cx
        .update_window(handle, |_, window, _| status(window))
        .unwrap();
    back_to_chosen_tab(cx, handle);
    said
}

/// Wait until the view's line says `part`, looking at the view as a reviewer
/// does, and then return to the tab that was chosen before.
fn wait_for_status(cx: &mut TestAppContext, handle: AnyWindowHandle, part: &'static str) {
    let shown = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-analyzers").is_some()
        })
        .unwrap();
    if !shown {
        open_analyzers(cx, handle);
    }
    settle_until(cx, handle, |window| {
        status(window).is_some_and(|text| text.contains(part))
    });
    back_to_chosen_tab(cx, handle);
}

/// Show the findings: open the Findings tab, as a reviewer does.
fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    FINDINGS_CHOSEN.set(true);
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

/// Open the Files tab, where the coverage total and the file rows are, and
/// forget which tab this file's reader last chose.
fn show_files(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    FINDINGS_CHOSEN.set(false);
    support::show_files(cx, handle);
}

/// Whether the list column shows the Findings tab or the Plugin runs view and
/// not the Files tab.
fn another_view_is_showing(window: &Window) -> bool {
    window.try_find("proofread-findings-tab").is_some()
        || window.try_find("proofread-plugin-runs-tab").is_some()
}

/// Tick or untick a finding in Finish review's GitHub list, opening the panel to
/// do it and closing it again.
fn leave_out_of_github(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window
            .try_find(format!("proofread-finish-tick/{id}"))
            .is_some()
    });
    click(cx, handle, &format!("proofread-finish-tick/{id}"));
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
}

/// Tick or untick a finding in the handoff, opening Finish review on that side
/// to do it and closing it again.
fn leave_out_of_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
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

/// How many findings Finish review has ticked on its open side, of how many.
fn ticked(window: &Window, prefix: &str) -> (usize, usize) {
    let ticks: Vec<_> = window
        .find_all_by_role(Role::CheckBox)
        .into_iter()
        .filter(|tick| {
            tick.path()
                .last()
                .is_some_and(|id| id.to_string().starts_with(prefix))
        })
        .collect();
    (
        ticks
            .iter()
            .filter(|tick| tick.checked() == Some(true))
            .count(),
        ticks.len(),
    )
}

/// Remove a finding as a reviewer does: bring its card into view from the
/// Findings tab and choose Remove in the card's menu.
fn remove_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    click(cx, handle, &format!("proofread-finding-row/{id}"));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(format!("proofread-finding-more/{id}"), cx);
        window.render_frame(cx);
        window.within("popup-menu").click(0usize, cx);
    })
    .expect("remove from the card's menu");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn draft_rows(window: &Window) -> Vec<String> {
    // Rows are read off the screen, so a test that reads them on another tab
    // would see none and pass or fail for the wrong reason.
    assert!(
        window.try_find("proofread-findings-tab").is_some(),
        "the Findings tab must be showing to read its rows"
    );
    support::finding_rows(window)
        .into_iter()
        .map(|(_, label)| label)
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

/// The coverage lane of a file's row: its symbol's name in words.
fn lane_of(window: &Window, path: &str) -> String {
    let row = row_of(window, path).unwrap_or_else(|| panic!("a row for {path}"));
    let lanes = window.find_all_by_role(Role::Label);
    lanes
        .into_iter()
        .find(|lane| {
            lane.visible()
                && row.bounds().contains(&lane.bounds().center())
                && lane.label().is_some_and(|label| {
                    label.starts_with("Reviewed")
                        || label == "Not reviewed"
                        || label.starts_with("Needs another look")
                })
        })
        .and_then(|lane| lane.label().map(str::to_owned))
        .unwrap_or_else(|| panic!("a coverage lane on the row of {path}"))
}

fn click_element(window: &mut Window, element: &ElementSnapshot, cx: &mut gpui_kit::App) {
    let center = element.bounds().center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// Select the file `path` as a reviewer clicks its row.
fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &str) {
    show_files(cx, handle);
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
    assert!(
        !another_view_is_showing(window),
        "the Files tab must be showing to read its coverage total"
    );
    label_of(window, "proofread-files-coverage")
}

// ---------------------------------------------------------------------------
// A run on a local branch review
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn a_run_adds_attributed_private_findings_and_named_coverage_in_the_background(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");

    show_draft(cx, handle);
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let status = said.clone().unwrap();
        assert_eq!(
            status,
            "Example analyzer: added 3 findings, marked 2 files reviewed"
        );
        let rows = draft_rows(window);
        assert_eq!(rows.len(), 3, "{rows:#?}");
        for row in &rows {
            assert!(
                row.contains("Finding from Example analyzer (plugin, run 1)"),
                "attributed to the analyzer, not the reviewer: {row}"
            );
        }
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            total(window).is_some_and(|text| text.contains("2 by Example analyzer")),
            "{:?}",
            total(window)
        );
    })
    .unwrap();
    // Like any other finding, they are in the handoff.
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(ticked(window, "proofread-finish-handoff-tick/"), (3, 3));
    })
    .unwrap();
    press(cx, handle, "escape");
}

/// Press the example analyzer's own control, which toggles whether it holds
/// its answers back: a click anywhere in its view.
fn toggle_hold(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    toggle_hold_of(cx, handle, ANALYZER_PLUGIN);
}

/// The same, for the package installed as `plugin`: a click in the body of its
/// view, below the host's header band.
fn toggle_hold_of(cx: &mut TestAppContext, handle: AnyWindowHandle, plugin: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click_at(
            format!("proofread-plugin-view/{plugin}"),
            gpui_kit::point(gpui_kit::px(60.), gpui_kit::px(64.)),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap_or_else(|error| panic!("hold {plugin}: {error}"));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Make the example analyzer wait for its own work, as a real one might.
fn hold(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    toggle_hold(cx, handle);
}

#[gpui_kit::test]
fn the_reviewer_keeps_reading_and_writing_while_a_run_is_in_the_background(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);

    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let text = status(window).expect("a quiet status");
        assert!(
            text.starts_with("Example analyzer: running in the background"),
            "{text}"
        );
        assert!(
            window.try_find("dialog").is_none(),
            "the run is not modal: no dialog stands in the way"
        );
    })
    .unwrap();

    // Still reading and writing: leave the view, step to the next file and write a finding.
    show_files(cx, handle);
    press(cx, handle, "]");
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
    type_text(cx, handle, "My own note while it runs.");
    press(cx, handle, "ctrl-enter");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs. 1 plugin run running"),
            "the menu shows from the Files tab that a run is going"
        );
    })
    .unwrap();

    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = draft_rows(window);
        assert_eq!(rows.len(), 4, "{rows:#?}");
        let own: Vec<_> = rows
            .iter()
            .filter(|row| row.contains("My own note while it runs."))
            .collect();
        assert_eq!(own.len(), 1);
        assert!(
            !own[0].contains("Finding from Example analyzer"),
            "the reviewer's own finding is not attributed to the analyzer: {}",
            own[0]
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row.contains("Finding from Example analyzer (plugin, run 1)"))
                .count(),
            3
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Manual, Automatic and Off
// ---------------------------------------------------------------------------

const BINARY: &str = "assets/logo.bin";
const CLEAN: &str = "src/clean.rs";
const UTIL: &str = "src/util.rs";
const LIB: &str = "src/lib.rs";

#[gpui_kit::test]
fn off_prevents_analyzer_coverage_writes_and_turning_it_back_on_conjures_none(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    // The reviewer has a mark of their own, so there is a coverage file whose
    // bytes can be compared.
    open_file(cx, handle, BINARY);
    press(cx, handle, "r");
    let before = world.coverage_bytes();
    assert_eq!(before.len(), 1);

    world.prefer("off");
    let (mut off, handle) = world.restart(cx);
    off.update_window(handle, |_, window, _| {
        assert!(total(window).is_none(), "Off hides the counters");
    })
    .unwrap();
    run(&mut off, handle, ANALYZER);
    wait_for_status(&mut off, handle, "added 3 findings");
    let said = status_line(&mut off, handle);
    off.update_window(handle, |_, _, _| {
        let text = said.clone().unwrap();
        assert_eq!(
            text,
            "Example analyzer: added 3 findings · 2 coverage marks were not recorded because \
             coverage is off"
        );
    })
    .unwrap();
    assert_eq!(
        world.coverage_bytes(),
        before,
        "nothing was recorded and nothing was erased: the store is byte for byte as it was"
    );

    // Turning coverage back on shows the reviewer's mark and none of the
    // analyzer's.
    world.prefer("manual");
    let (mut on, handle) = world.restart(&mut off);
    on.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("1 of 5 reviewed · 1 by you"));
        assert!(
            !file_row(window, CLEAN).contains("reviewed"),
            "{}",
            file_row(window, CLEAN)
        );
    })
    .unwrap();

    // A later run, with coverage on, marks them; its findings are not added
    // twice.
    run(&mut on, handle, ANALYZER);
    wait_for_status(&mut on, handle, "marked 2 files reviewed");
    let said = status_line(&mut on, handle);
    on.update_window(handle, |_, window, _| {
        let text = said.clone().unwrap();
        assert!(
            text.contains("3 it contributed earlier were left as they are"),
            "{text}"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("3 of 5 reviewed · 1 by you · 2 by Example analyzer")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn automatic_coverage_leaves_the_plugin_marks_in_the_same_total(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    world.prefer("automatic");
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer")
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer")
        );
        // A plugin's mark says whose it is in words on the file's own row.
        let marked_by_plugin = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .filter(|row| row.visible())
            .filter(|row| {
                row.label()
                    .is_some_and(|label| label.ends_with("reviewed by the plugin Example analyzer"))
            })
            .count();
        assert_eq!(marked_by_plugin, 2, "each marked file says by whom");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_plugin_mark_is_named_in_the_row_the_header_and_the_total_and_never_replaces_another_mark(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    // The reviewer read this file first.
    open_file(cx, handle, UTIL);
    press(cx, handle, "r");

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 1 file reviewed");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let text = said.clone().unwrap();
        assert!(text.contains("1 file was already covered"), "{text}");
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 1 by you · 1 by Example analyzer")
        );
        assert_eq!(
            file_row(window, UTIL),
            "Modified: src/util.rs, reviewed",
            "the reviewer's mark is still the reviewer's"
        );
        assert!(
            file_row(window, CLEAN).ends_with(", reviewed by the plugin Example analyzer"),
            "{}",
            file_row(window, CLEAN)
        );
        let lane = lane_of(window, CLEAN);
        assert!(
            lane.starts_with("Reviewed by plugin Example analyzer (plugin, run 1) · "),
            "{lane}"
        );
    })
    .unwrap();

    // The file's header says who and when.
    open_file(cx, handle, CLEAN);
    cx.update_window(handle, |_, window, _| {
        let line = label_of(window, "proofread-file-mark/src/clean.rs").unwrap();
        assert!(
            line.starts_with("Reviewed by plugin Example analyzer (plugin, run 1) · 20"),
            "{line}"
        );
        // In words, on the collapsed header, as for a mark of the reviewer's.
        assert!(
            window
                .find_all_by_label("Expand src/clean.rs")
                .iter()
                .any(|chevron| chevron.visible()),
            "the analyzer's mark collapses the file"
        );
        assert!(
            window
                .find_all_by_role(Role::Status)
                .iter()
                .any(|status| status.visible()
                    && status.label().is_some_and(
                        |label| label.starts_with("Reviewed by plugin Example analyzer")
                    )),
            "and the header says who marked it"
        );
    })
    .unwrap();

    // `u` reverses an analyzer's mark like any other.
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("1 of 5 reviewed · 1 by you"));
        assert_eq!(file_row(window, CLEAN), "Added: src/clean.rs");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_reviewer_reading_a_file_the_analyzer_marked_makes_the_mark_theirs(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");

    open_file(cx, handle, UTIL);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 1 by you · 1 by Example analyzer")
        );
        assert_eq!(file_row(window, UTIL), "Modified: src/util.rs, reviewed");
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Late results
// ---------------------------------------------------------------------------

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
) {
    repository.advance("Push again", lib, util);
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

fn assert_nothing_written(world: &World, window: &Window) {
    let text = world.draft_text();
    assert!(
        !text.contains("\"origin\""),
        "no finding was written by the run: {text}"
    );
    assert!(
        !world
            .coverage_bytes()
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("plugin")),
        "no mark was written by the run"
    );
    assert!(
        total(window).is_none_or(|text| !text.contains("Example analyzer")),
        "{:?}",
        total(window)
    );
}

#[gpui_kit::test]
fn a_result_that_arrives_after_update_review_writes_nothing_and_says_so(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    update_review(cx, handle, &repository, LIB_AFTER, "fn util() { 2 }\n");
    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: result discarded: the review moved to a newer comparison. \
                 Nothing was written."
            )
        );
        assert_eq!(draft_count(window), "Findings · 0");
        assert_nothing_written(&world, window);
    })
    .unwrap();
    assert!(
        world.draft_text().contains("\"outcome\": \"discarded\""),
        "the run is on record as discarded: {}",
        world.draft_text()
    );

    // A run started on the comparison now on screen applies.
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = draft_rows(window);
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter().all(|row| row.contains("run 2")),
            "the discarded run kept its number: {rows:#?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_result_that_arrives_after_the_comparison_mode_changed_writes_nothing(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    cx.update_window(handle, |_, window, cx| support::open_comparison(window, cx))
        .expect("open Comparison…");
    click(cx, handle, "proofread-branch-mode/tip-to-tip");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
    });
    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            said.clone()
                .unwrap()
                .contains("the review moved to a newer comparison"),
            "{:?}",
            said.clone()
        );
        assert_nothing_written(&world, window);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_result_that_arrives_after_another_review_was_opened_writes_nothing_into_it(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    compare(cx, handle, "main", "extra");
    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some("Example analyzer: result discarded: another review was opened. Nothing was written.")
        );
        assert_eq!(draft_count(window), "Findings · 0", "the other review's draft");
        assert_nothing_written(&world, window);
    })
    .unwrap();
    assert!(
        world.draft_text().contains("\"outcome\": \"discarded\""),
        "the run is recorded in the review it ran for: {}",
        world.draft_text()
    );
}

#[gpui_kit::test]
fn a_result_from_before_the_same_review_was_opened_again_writes_nothing(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    // Read another review of the same target, then come back to the one the run
    // was started on: the same review key and the same pinned revisions, but a
    // new visit.
    compare(cx, handle, "main", "extra");
    compare(cx, handle, "main", "topic");
    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: result discarded: the review was opened again before its \
                 result arrived. Nothing was written."
            )
        );
        assert_eq!(draft_count(window), "Findings \u{b7} 0");
        assert_nothing_written(&world, window);
    })
    .unwrap();
    assert!(
        world.draft_text().contains("\"outcome\": \"discarded\""),
        "the run is on record as discarded: {}",
        world.draft_text()
    );

    // The review on screen now has its own run, which applies.
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings");
}

/// Wait until the draft on disk records `part`, reading what a run wrote as a
/// reviewer's restart would.
fn wait_for_draft(cx: &mut TestAppContext, handle: AnyWindowHandle, world: &World, part: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        settle_frames(cx, handle);
        if world.draft_text().contains(part) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the draft never recorded {part}: {}", world.draft_text());
}

#[gpui_kit::test]
fn a_failure_from_before_another_review_was_opened_is_recorded_there_and_not_said_here(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().mode("throw")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    // Another review is opened before the first analyzer answers, and the
    // answer then fails.
    compare(cx, handle, "main", "extra");
    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: result discarded: another review was opened. Nothing was \
                 written."
            )
        );
        assert_eq!(
            draft_count(window),
            "Findings \u{b7} 0",
            "the other review's draft"
        );
        assert_nothing_written(&world, window);
    })
    .unwrap();
    // The failure is still on record in the review it ran for: it is news of
    // that review, not of the one now on screen.
    assert!(
        world.draft_text().contains("\"outcome\": \"failed\""),
        "the failed run is recorded in the review it ran for: {}",
        world.draft_text()
    );
}

#[gpui_kit::test]
fn a_dropped_result_from_before_the_same_review_was_opened_again_keeps_the_newer_status(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example(), Package::second("normal")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    // Another review, then this one again: a new visit of the same key and
    // pins. The first visit's run is still held.
    compare(cx, handle, "main", "extra");
    compare(cx, handle, "main", "topic");

    // The re-entered review has its own run, which answers and sets its status.
    run(cx, handle, "second-analyzer");
    wait_for_status(cx, handle, "Second analyzer: added 3 findings");

    // The first visit's plugin is unloaded: its run ends as dropped, after the
    // newer status was already said.
    click(
        cx,
        handle,
        &format!("proofread-plugin-unload/{ANALYZER_PLUGIN}"),
    );
    wait_for_draft(cx, handle, &world, "\"outcome\": \"discarded\"");
    let said = status_line(cx, handle);
    assert!(
        said.as_deref()
            .is_some_and(|text| text.starts_with("Second analyzer: added 3 findings")),
        "the re-entered review keeps its own status: {said:?}"
    );
    assert!(
        world.draft_text().contains("\"outcome\": \"applied\""),
        "the second analyzer's result is still on record: {}",
        world.draft_text()
    );
}

#[gpui_kit::test]
fn reopening_the_repository_clears_what_the_last_run_said_about_the_closed_review(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added");
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(repository.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .unwrap();
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-branch-review").is_none());
    })
    .unwrap();
    // The same review opened again says nothing of the run that was on the
    // closed one.
    compare(cx, handle, "main", "topic");
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(status(window), None, "the status described a closed review");
    })
    .unwrap();
}

#[gpui_kit::test]
fn disabling_the_plugin_while_a_result_is_pending_drops_it_and_keeps_the_draft(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
    type_text(cx, handle, "Mine, written before.");
    press(cx, handle, "ctrl-enter");
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    click(
        cx,
        handle,
        &format!("proofread-plugin-unload/{ANALYZER_PLUGIN}"),
    );
    wait_for_status(cx, handle, "result discarded");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: result discarded: the plugin was disabled or unloaded before \
                 it answered. Nothing was written."
            )
        );
        assert_eq!(
            draft_count(window),
            "Findings · 1",
            "the reviewer's finding stays"
        );
    })
    .unwrap();
    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-analyzers-none").is_some());
        assert!(
            window
                .try_find(format!("proofread-analyzer-run/{ANALYZER}"))
                .is_none(),
            "a disabled plugin's analyzer is not offered"
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Failures, invalid results and several analyzers
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn an_analyzer_that_fails_says_so_and_costs_the_review_nothing(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().mode("throw")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
    type_text(cx, handle, "Mine.");
    press(cx, handle, "ctrl-enter");

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "failed");
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let element = window.find("proofread-analyzer-status");
        assert_eq!(element.role(), Some(Role::Alert), "a failure is an alert");
        let text = element.label().unwrap().to_owned();
        assert!(
            text.starts_with("Example analyzer: failed: ")
                && text.contains("the example analyzer was told to fail")
                && text.ends_with("Your draft and the other plugins are untouched."),
            "{text}"
        );
        assert!(
            !text.contains("\n") && !text.contains("main.js") && !text.contains("/tmp"),
            "no stack or local path in a reviewer's sentence: {text}"
        );
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 1");
        assert_eq!(total(window), None, "a failed analyzer marks nothing");
    })
    .unwrap();
    assert!(world.draft_text().contains("\"outcome\": \"failed\""));
}

#[gpui_kit::test]
fn an_answer_that_breaks_the_contract_as_a_whole_is_refused_and_says_why(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().mode("schema")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "failed");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let text = said.clone().unwrap();
        assert!(
            text.contains(
                "its result was refused: the result's schema is `proofread.analyzer-result/9`, \
                 expected `proofread.analyzer-result/1`"
            ),
            "{text}"
        );
        assert_eq!(draft_count(window), "Findings · 0");
    })
    .unwrap();
}

#[gpui_kit::test]
fn items_that_break_the_contract_are_refused_one_by_one_and_the_rest_is_kept(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().mode("items")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 1 finding");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, _, _| {
        let text = said.clone().unwrap();
        assert!(
            text.starts_with("Example analyzer: added 1 finding, marked 1 file reviewed · "),
            "{text}"
        );
        assert!(
            text.contains(
                "7 items were refused for breaking the analyzer contract (the first 5 are listed: "
            ),
            "{text}"
        );
        assert!(
            text.contains("finding 2: `file` \"no/such/file\" is not in this comparison"),
            "{text}"
        );
        assert!(
            text.contains("finding 3: line 100000 is not a line of the modified side of"),
            "{text}"
        );
        assert!(
            text.contains("finding 4: `key` \"good\" was already used"),
            "{text}"
        );
        assert!(
            text.contains("withdrawal 1: must be a key string, got a number"),
            "{text}"
        );
        assert!(!text.contains("and 2 more"), "{text}");
    })
    .unwrap();
    // Inspect says the same: seven refused, the first five reasons listed.
    inspect(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        let refused = lines(window, "proofread-inspect-refused");
        assert!(refused[0].contains("7 items were refused"), "{refused:#?}");
        assert!(
            refused[1].contains("Only the first 5 reasons are kept for a run; the other 2"),
            "{refused:#?}"
        );
        assert_eq!(refused.len(), 2 + 5, "{refused:#?}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn one_analyzer_failing_leaves_another_analyzers_work_and_the_draft(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example(), Package::second("throw")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    // The second analyzer is listed beside the first and fails while the first
    // is still working.
    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-analyzer-run/example-analyzer")
                .is_some()
        );
        assert!(
            window
                .try_find("proofread-analyzer-run/second-analyzer")
                .is_some()
        );
        assert_eq!(
            window
                .find("proofread-analyzer-run/example-analyzer")
                .disabled(),
            Some(true),
            "a run is not started twice"
        );
    })
    .unwrap();
    click(cx, handle, "proofread-analyzer-run/second-analyzer");
    wait_for_status(cx, handle, "Second analyzer: failed");

    toggle_hold(cx, handle);
    wait_for_status(cx, handle, "Example analyzer: added 3 findings");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_rows(window).len(), 3);
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer")
        );
    })
    .unwrap();
    let text = world.draft_text();
    assert!(text.contains("\"outcome\": \"failed\"") && text.contains("\"outcome\": \"applied\""));
}

#[gpui_kit::test]
fn two_analyzers_each_name_their_own_findings_and_marks(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example(), Package::second("normal")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(
        cx,
        handle,
        "Example analyzer: added 3 findings, marked 2 files reviewed",
    );
    run(cx, handle, "second-analyzer");
    wait_for_status(
        cx,
        handle,
        "Second analyzer: added 3 findings · 2 files were already covered",
    );
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 6");
        // The rows on screen name their own plugin.
        let rows = draft_rows(window);
        for title in ["Example analyzer", "Second analyzer"] {
            assert!(
                rows.iter()
                    .any(|row| row.contains(&format!("Finding from {title} (plugin, run "))),
                "{rows:#?}"
            );
        }
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer"),
            "a mark another source made is not replaced or doubled"
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Who may run, reruns, edits and restarts
// ---------------------------------------------------------------------------

/// Approve the plugin `id` through the production plugin sheet.
fn approve(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    support::run_command_via(cx, handle, "Plugins");
    // The sheet's list scrolls: turn the wheel until the control is on screen.
    let button = format!("plugin-approve-{id}");
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..60 {
            if reachable(window, &button) {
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
    click(cx, handle, &button);
    click(cx, handle, "plugins-close");
    settle_frames(cx, handle);
}

#[gpui_kit::test]
fn an_unapproved_analyzer_cannot_run_and_an_approved_one_can(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[], &[Package::example()]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);

    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-analyzers-none").is_some());
        assert!(
            window
                .try_find(format!("proofread-analyzer-run/{ANALYZER}"))
                .is_none(),
            "no code of the plugin has run, so it offers nothing to run"
        );
    })
    .unwrap();
    show_files(cx, handle);

    approve(cx, handle, ANALYZER_PLUGIN);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");
    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = label_of(window, &format!("proofread-analyzer/{ANALYZER}")).unwrap();
        assert!(row.contains("installed by you and approved"), "{row}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_view_names_where_a_bundled_analyzer_comes_from(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = label_of(window, &format!("proofread-analyzer/{ANALYZER}")).unwrap();
        assert_eq!(
            row,
            format!("{TITLE}, ships with Proofread (plugin {ANALYZER_PLUGIN})")
        );
        assert!(
            window
                .find(format!("proofread-analyzer-run/{ANALYZER}"))
                .label()
                .is_some_and(
                    |label| label.starts_with("Run Example analyzer: start it in the background")
                ),
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn nothing_can_run_without_a_review_and_the_palette_says_so(cx: &mut TestAppContext) {
    let world = World::bundled();
    let handle = world.open(cx);
    cx.update_window(handle, |_, window, cx| {
        for (query, id) in [
            ("run an analyzer", "run-analyzer"),
            ("plugin runs", "plugin-runs"),
        ] {
            let label = support::command_label(window, cx, query, id)
                .unwrap_or_else(|| panic!("the palette lists {id}"));
            assert!(
                label.contains("Findings belong to a branch review or a pull request."),
                "{id} says why it cannot be used: {label}"
            );
        }
        assert!(
            window.try_find("proofread-analyzers").is_none(),
            "there is no list column to show analyzers without a review"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_rerun_does_not_duplicate_what_the_analyzer_already_contributed(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "nothing to add");
    show_draft(cx, handle);
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: nothing to add · 3 it contributed earlier were left as they \
                 are · 2 files were already covered"
            )
        );
        assert_eq!(draft_count(window), "Findings · 3");
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer")
        );
    })
    .unwrap();
    show_draft(cx, handle);
    // A finding the reviewer removed is not brought back by the next run.
    remove_finding(cx, handle, "finding-1");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "nothing to add");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 2");
    })
    .unwrap();
}

/// The id of the draft finding whose row in the Findings tab holds `words`.
fn finding_with(window: &Window, words: &str) -> String {
    support::finding_rows(window)
        .into_iter()
        .find(|(_, label)| label.contains(words))
        .map(|(id, _)| id)
        .unwrap_or_else(|| {
            panic!(
                "a row of the Findings tab holding {words:?}: {:#?}",
                visible_labels(window)
            )
        })
}

#[gpui_kit::test]
fn editing_an_analyzers_finding_keeps_its_attribution_and_says_the_reviewer_edited_it(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings");
    show_draft(cx, handle);
    let id = cx
        .update_window(handle, |_, window, _| {
            finding_with(window, "still has a FIXME")
        })
        .unwrap();
    click(cx, handle, &format!("proofread-finding-row/{id}"));
    click(cx, handle, &format!("proofread-finding-edit/{id}"));
    // The composer is drawn once the diff has scrolled to its place.
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input("I will write this guide myself.", cx);
        window.press("ctrl-enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        draft_rows(window)
            .iter()
            .any(|row| row.contains("I will write this guide myself."))
    });
    cx.update_window(handle, |_, window, _| {
        let row = draft_rows(window)
            .into_iter()
            .find(|row| row.contains("I will write this guide myself."))
            .unwrap();
        assert!(
            row.starts_with("Finding from Example analyzer (plugin, run 1)"),
            "the original attribution stays: {row}"
        );
        assert!(
            row.contains(
                "Edited by you since Example analyzer's run 1; the words are now yours, and it \
                 is still attributed to that run."
            ),
            "{row}"
        );
    })
    .unwrap();
    // The card says whose it is, and that the reviewer has edited it since.
    cx.update_window(handle, |_, window, _| {
        let whose = window
            .try_find(format!("proofread-finding-whose/{id}"))
            .and_then(|element| element.label().map(str::to_owned));
        assert_eq!(
            whose.as_deref(),
            Some("From the plugin Example analyzer, run 1 on the file"),
            "{:#?}",
            visible_labels(window)
        );
        let note = window
            .try_find(format!("proofread-finding-note0/{id}"))
            .and_then(|element| element.label().map(str::to_owned))
            .unwrap_or_default();
        assert!(
            note.starts_with("Edited by you since Example analyzer's run 1"),
            "{note}"
        );
    })
    .unwrap();
    // An analyzer finding the reviewer did not touch says nothing of the kind.
    cx.update_window(handle, |_, window, _| {
        let untouched = draft_rows(window)
            .into_iter()
            .find(|row| row.contains("A TODO was added"))
            .unwrap();
        assert!(!untouched.contains("Edited by you"), "{untouched}");
    })
    .unwrap();
    // A rerun leaves the reviewer's version alone.
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "nothing to add");
    cx.update_window(handle, |_, window, _| {
        assert!(
            draft_rows(window)
                .iter()
                .any(|row| row.contains("I will write this guide myself.")),
        );
        assert!(
            !draft_rows(window)
                .iter()
                .any(|row| row.contains("still has a FIXME")),
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn findings_attribution_marks_and_the_run_record_survive_a_restart(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");
    let text = world.draft_text();
    for wanted in [
        "\"plugin\": \"dev.proofread.fixture.analyzer\"",
        "\"title\": \"Example analyzer\"",
        "\"run\": 1",
        "\"key\": \"summary\"",
        "\"outcome\": \"applied\"",
        "\"analyzer\": \"example-analyzer\"",
        "\"added\": 3",
        "\"marked\": 2",
    ] {
        assert!(text.contains(wanted), "{wanted}: {text}");
    }

    let mut restarted = cx.new_app();
    let reopened = world.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    show_draft(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            let rows = draft_rows(window);
            assert_eq!(rows.len(), 3);
            assert!(
                rows.iter()
                    .all(|row| row.starts_with("Finding from Example analyzer (plugin, run 1)")),
                "{rows:#?}"
            );
        })
        .unwrap();
    show_files(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 5 reviewed · 2 by Example analyzer")
            );
            assert!(file_row(window, CLEAN).ends_with(", reviewed by the plugin Example analyzer"));
        })
        .unwrap();
    // The next run is the next number, and nothing is added twice.
    run(&mut restarted, reopened, ANALYZER);
    wait_for_status(&mut restarted, reopened, "nothing to add");
    assert!(world.draft_text().contains("\"number\": 2"));
}

#[gpui_kit::test]
fn marks_follow_the_update_rules_an_identical_change_stays_and_a_changed_one_needs_another_look(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");

    // The author changes util.rs and leaves clean.rs as it was.
    update_review(cx, handle, &repository, LIB_AFTER, "fn util() { 2 }\n");
    cx.update_window(handle, |_, window, _| {
        assert!(
            file_row(window, CLEAN).ends_with(", reviewed by the plugin Example analyzer"),
            "{}",
            file_row(window, CLEAN)
        );
        assert!(
            file_row(window, UTIL).contains(", needs another look: "),
            "{}",
            file_row(window, UTIL)
        );
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 5 reviewed · 1 by Example analyzer · 1 needs another look")
        );
    })
    .unwrap();
    // The analyzer, run again, covers the changed file for the change on screen.
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 1 file reviewed");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 5 reviewed · 2 by Example analyzer")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_keyboard_alone_runs_an_analyzer_and_reaches_its_findings(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);

    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .find(format!("proofread-analyzer-run/{ANALYZER}"))
                .focused(),
            Some(true),
            "the keyboard lands on Run"
        );
    })
    .unwrap();
    press(cx, handle, "enter");
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");

    show_draft(cx, handle);
    let id = cx
        .update_window(handle, |_, window, _| {
            finding_with(window, "A TODO was added")
        })
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, &format!("proofread-finding-row/{id}"));
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-selected-path").as_deref() == Some("src/lib.rs")
    });
}

// ---------------------------------------------------------------------------
// The plugin sheet lists every plugin and scrolls
// ---------------------------------------------------------------------------

/// Whether `id` is on screen: drawn, and inside the window.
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

fn plugin_sheet_is_reachable_at(
    cx: &mut TestAppContext,
    size: impl FnOnce(&mut TestAppContext) -> gpui_kit::Size<gpui_kit::Pixels>,
) {
    let world = World::new(
        &[Package::example()],
        &[
            Package::second("normal"),
            Package::second("normal").renamed(),
        ],
    );
    let repository = Repository::new();
    let handle = world.open(cx);
    // In a review, which is where a reviewer reaches for plugins, and then in
    // the window the sheet must fit.
    review_topic(cx, handle, &repository);
    let size = size(cx);
    cx.simulate_window_resize(handle, size);
    settle_frames(cx, handle);
    support::run_command_via(cx, handle, "Plugins");

    let manual = [
        "dev.proofread.fixture.second-analyzer",
        "dev.proofread.fixture.third-analyzer",
    ];
    let bundled = [
        "dev.proofread.github",
        "dev.proofread.markdown-handoff",
        ANALYZER_PLUGIN,
    ];

    // By keyboard: Tab reaches every control, and brings it on screen.
    for id in manual
        .iter()
        .map(|id| format!("plugin-approve-{id}"))
        .chain(manual.iter().map(|id| format!("plugin-deny-{id}")))
        .chain(bundled.iter().map(|id| format!("plugin-unload-{id}")))
    {
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, &id);
            window.render_frame(cx);
        })
        .unwrap();
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                reachable(window, &id),
                "{id} has the keyboard and is on screen at {size:?}"
            );
        })
        .unwrap();
    }

    // By pointer: turn the wheel until the last plugin's control is on screen,
    // and press it.
    let last = format!("plugin-approve-{}", manual[1]);
    cx.update_window(handle, |_, window, cx| {
        // On screen is not enough: the pointer reaches the control only where
        // the list shows it, so the wheel turns until the whole control is
        // inside the list's own viewport.
        let in_list = |window: &Window| {
            let list = window.find("plugins-list").bounds();
            let control = window.find(last.clone()).bounds();
            reachable(window, &last)
                && control.top() >= list.top()
                && control.bottom() <= list.bottom()
        };
        for _ in 0..60 {
            if in_list(window) {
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
        assert!(in_list(window), "{last} is reachable by wheel and pointer");
        window.click(last.clone(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find(format!("plugin-unload-{}", manual[1]))
            .is_some()
    });
}

#[gpui_kit::test]
fn every_plugins_controls_are_reachable_in_the_sheet_at_1366_by_768(cx: &mut TestAppContext) {
    plugin_sheet_is_reachable_at(cx, |_| {
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.))
    });
}

#[gpui_kit::test]
fn every_plugins_controls_are_reachable_in_the_sheet_at_the_minimum_window(
    cx: &mut TestAppContext,
) {
    // 40rem wide, at the application's rem and in the shortest window.
    plugin_sheet_is_reachable_at(cx, |cx| cx.update(|cx| proofread::min_window_size(cx)));
}

// ---------------------------------------------------------------------------
// A pull request: no verdict, no selection, nothing sent
// ---------------------------------------------------------------------------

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
                path: "src/lib.rs",
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn one() {}\n// TODO: read twice\n"),
            },
            PrFile {
                path: "docs/notes.md",
                previous: None,
                status: "added",
                old: None,
                new: Some("# Reader notes\n"),
            },
        ],
    }
}

#[gpui_kit::test]
fn on_a_pull_request_a_run_chooses_no_verdict_selects_nothing_and_sends_nothing(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings, marked 1 file reviewed");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = draft_rows(window);
        assert_eq!(rows.len(), 2, "{rows:#?}");
        for row in &rows {
            assert!(
                row.contains("Finding from Example analyzer (plugin, run 1)"),
                "{row}"
            );
        }
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 2 reviewed · 1 by Example analyzer")
        );
    })
    .unwrap();
    // A contributed finding is in both selections like any other.
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(ticked(window, "proofread-finish-tick/"), (2, 2));
    })
    .unwrap();
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(ticked(window, "proofread-finish-handoff-tick/"), (2, 2));
    })
    .unwrap();
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });

    // Finish review has no verdict chosen, though the findings are in and
    // ticked.
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict: none chosen yet")
        );
        let ticked = window
            .elements()
            .into_iter()
            .filter(|element| {
                element
                    .label()
                    .is_some_and(|label| label.starts_with("Include in the review:"))
                    && element.checked() == Some(true)
            })
            .count();
        assert_eq!(ticked, 2, "both contributed findings are ticked by default");
        assert_eq!(
            label_of(window, "proofread-finish-blocked").as_deref(),
            Some("Choose a verdict first.")
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    // The handoff has them too, and exporting is the reviewer's to do.
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-finish-handoff-selected")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-finish-handoff-selected")
                .unwrap()
                .starts_with("2 findings selected for the handoff"),
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    assert!(github.writes().is_empty(), "the endpoint received no write");
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET"),
        "{:?}",
        github.received()
    );
}

#[gpui_kit::test]
fn findings_from_an_analyzer_are_in_the_selection_like_any_other_and_the_reviewer_can_leave_one_out(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    show_draft(cx, handle);
    let id = cx
        .update_window(handle, |_, window, _| {
            finding_with(window, "A TODO was added")
        })
        .unwrap();
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            ticked(window, "proofread-finish-tick/"),
            (2, 2),
            "in the selection like any other"
        );
    })
    .unwrap();
    click(cx, handle, &format!("proofread-finish-tick/{id}"));
    cx.update_window(handle, |_, window, _| {
        assert_eq!(ticked(window, "proofread-finish-tick/"), (1, 2));
        assert_eq!(
            window.find(format!("proofread-finish-tick/{id}")).checked(),
            Some(false),
            "left out"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty(), "selecting is not sending");
}

#[gpui_kit::test]
fn a_run_nothing_answers_ends_as_failed_and_a_later_answer_writes_nothing(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    hold(cx, handle);
    run(cx, handle, ANALYZER);
    settle_frames(cx, handle);

    cx.executor()
        .advance_clock(proofread_extensions::ANALYSIS_TIMEOUT + std::time::Duration::from_secs(1));
    wait_for_status(cx, handle, "failed");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, _, _| {
        assert_eq!(
            said.as_deref(),
            Some(
                "Example analyzer: failed: it did not answer within 120 s. Your draft and the \
                 other plugins are untouched."
            )
        );
    })
    .unwrap();
    // The analyzer finally answers: the run is over, so nothing is written.
    toggle_hold(cx, handle);
    settle_frames(cx, handle);
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(said.clone().unwrap().contains("did not answer"));
        assert_eq!(draft_count(window), "Findings · 0");
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Updating and withdrawing, explicit unreviewing, inspecting and undoing a run
// ---------------------------------------------------------------------------

fn evolving() -> World {
    World::new(&[Package::example().mode("evolve")], &[])
}

/// Open the list of runs: the palette's Plugin runs…
fn open_runs(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    support::run_command_via(cx, handle, "plugin runs");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-runs-heading").is_some()
    });
}

/// Open the list of runs and Inspect run `number`, as a reviewer does.
fn inspect(cx: &mut TestAppContext, handle: AnyWindowHandle, number: u64) {
    open_runs(cx, handle);
    click(cx, handle, &format!("proofread-runs-inspect/{number}"));
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
}

/// Every effect Inspect shows, as a screen reader names it.
fn effects(window: &Window) -> Vec<String> {
    (0..)
        .map_while(|index| label_of(window, &format!("proofread-inspect-effect/{index}")))
        .collect()
}

fn lines(window: &Window, prefix: &str) -> Vec<String> {
    (0..)
        .map_while(|index| label_of(window, &format!("{prefix}/{index}")))
        .collect()
}

fn effect_with(window: &Window, words: &str) -> String {
    effects(window)
        .into_iter()
        .find(|effect| effect.contains(words))
        .unwrap_or_else(|| panic!("an effect holding {words:?}: {:#?}", effects(window)))
}

/// From Inspect: open the undo preview.
fn preview_undo(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click(cx, handle, "proofread-runs-undo");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-undo-will-heading").is_some()
    });
}

/// Inspect run `number`, preview its undo and confirm it, then go back to the
/// tab that was chosen before.
fn undo_run(cx: &mut TestAppContext, handle: AnyWindowHandle, number: u64) {
    inspect(cx, handle, number);
    preview_undo(cx, handle);
    click(cx, handle, "proofread-runs-confirm");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    back_to_chosen_tab(cx, handle);
}

fn edit_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str, words: &str) {
    // The tab brings the card into view; the card's Edit control opens it.
    click(cx, handle, &format!("proofread-finding-row/{id}"));
    click(cx, handle, &format!("proofread-finding-edit/{id}"));
    // The composer is drawn once the diff has scrolled to its place.
    settle_until(cx, handle, |window| {
        window.try_find("proofread-composer").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input(words, cx);
        window.press("ctrl-enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        draft_rows(window).iter().any(|row| row.contains(words))
    });
}

fn id_of(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &'static str) -> String {
    cx.update_window(handle, |_, window, _| finding_with(window, words))
        .unwrap()
}

fn row_with(window: &Window, words: &str) -> Option<String> {
    draft_rows(window)
        .into_iter()
        .find(|row| row.contains(words))
}

#[gpui_kit::test]
fn a_later_run_updates_and_withdraws_its_own_untouched_findings_and_may_contribute_again(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = evolving();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
    type_text(cx, handle, "My own note, which no analyzer can reach.");
    press(cx, handle, "ctrl-enter");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let note = row_with(window, "Round 1").expect("the first round's note");
        assert!(
            note.contains("Finding from Example analyzer (plugin, run 1)"),
            "{note}"
        );
        assert!(row_with(window, "Temporary note, round 1.").is_some());
    })
    .unwrap();

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "updated 1 finding, withdrew 1 finding");
    cx.update_window(handle, |_, window, _| {
        let note = row_with(window, "Round 2").expect("the updated note");
        assert!(
            note.contains("Finding from Example analyzer (plugin, run 2)"),
            "attribution shows the newer run: {note}"
        );
        assert!(row_with(window, "Round 1").is_none());
        assert!(
            row_with(window, "Temporary note").is_none(),
            "the withdrawn finding is gone"
        );
        assert!(
            row_with(window, "My own note").is_some(),
            "never the reviewer's"
        );
        assert_eq!(draft_count(window), "Findings · 2");
    })
    .unwrap();

    // A withdrawn key may be contributed again later.
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 1 finding, updated 1 finding");
    cx.update_window(handle, |_, window, _| {
        assert!(row_with(window, "Temporary note, round 3.").is_some());
        assert!(row_with(window, "Round 3").is_some());
        assert_eq!(draft_count(window), "Findings · 3");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_finding_the_reviewer_edited_is_not_overwritten_or_withdrawn_but_leaving_one_out_is_not_touching_it(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = evolving();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    show_draft(cx, handle);
    let note = id_of(cx, handle, "Round 1");
    let temp = id_of(cx, handle, "Temporary note");
    edit_finding(cx, handle, &note, "My own words about this.");
    // Leaving a finding out of a destination is not touching it: the run may
    // still withdraw it.
    leave_out_of_handoff(cx, handle, &temp);

    run(cx, handle, ANALYZER);
    wait_for_status(
        cx,
        handle,
        "withdrew 1 finding \u{b7} 1 left as you have it (changed, removed or sent)",
    );
    cx.update_window(handle, |_, window, _| {
        assert!(row_with(window, "My own words about this.").is_some());
        assert!(row_with(window, "Round 2").is_none(), "not overwritten");
        assert!(
            row_with(window, "Temporary note, round 1.").is_none(),
            "withdrawn although the reviewer had left it out of the handoff"
        );
        assert_eq!(draft_count(window), "Findings · 1");
    })
    .unwrap();

    inspect(cx, handle, 2);
    cx.update_window(handle, |_, window, _| {
        let said = effect_with(window, "now says something else");
        assert!(
            said.contains("Round 2: the analyzer's current view."),
            "{said}"
        );
        assert!(said.contains("kept exactly as you have it; nothing was overwritten"));
        assert!(said.contains("edited by you"), "{said}");
        assert!(
            said.contains("it says \u{201c}My own words about this.\u{201d}"),
            "{said}"
        );
        assert!(
            window
                .find_all_by_label("withdrew a finding you had touched")
                .is_empty(),
            "the finding that was only left out was not touched"
        );
    })
    .unwrap();
    // The reviewer removes it: it stays removed, and a withdrawal of it is
    // already done.
    show_draft(cx, handle);
    remove_finding(cx, handle, &note);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "Example analyzer: ");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            row_with(window, "Round 3").is_none(),
            "a removed finding stays removed"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_finding_that_was_sent_is_not_overwritten_and_inspect_says_where_and_when(
    cx: &mut TestAppContext,
) {
    // Sending a review waits for the service on a thread of its own, which
    // wakes this window's task; the test scheduler accepts a wake from another
    // thread once parking is allowed, as for any test that mixes in real I/O.
    cx.executor().allow_parking();
    let github = GitHub::serving([pull_request()]);
    let world = World::new(&[Package::example().mode("evolve")], &[]).serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    show_draft(cx, handle);
    let temp = id_of(cx, handle, "Temporary note");
    // Only the first goes to GitHub; the run may still withdraw the other.
    leave_out_of_github(cx, handle, &temp);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    click(cx, handle, "proofread-finish-verdict/comment");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    press(cx, handle, "escape");
    assert_eq!(github.review_posts().len(), 1);

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "withdrew 1 finding");
    cx.update_window(handle, |_, window, _| {
        assert!(
            row_with(window, "Round 1").is_some(),
            "the sent finding keeps its words"
        );
        assert!(row_with(window, "Round 2").is_none());
    })
    .unwrap();
    inspect(cx, handle, 2);
    cx.update_window(handle, |_, window, _| {
        let said = effect_with(window, "now says something else");
        assert!(said.contains("sent to GitHub on "), "{said}");
        assert!(
            said.contains("octo/proofread/pull/12") || said.contains("github.com"),
            "{said}"
        );
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "nothing was sent again");
}

#[gpui_kit::test]
fn a_withdrawal_of_a_key_it_never_contributed_or_another_plugins_is_refused_and_a_failure_deletes_nothing(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = World::new(
        &[
            Package::example().mode("evolve"),
            Package::second("meddle"),
            Package::second("throw").renamed(),
        ],
        &[],
    );
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("choose the whole change from the Finding menu");
    cx.run_until_parked();
    type_text(cx, handle, "Mine.");
    press(cx, handle, "ctrl-enter");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    show_draft(cx, handle);

    run(cx, handle, "second-analyzer");
    wait_for_status(
        cx,
        handle,
        "3 items were refused for breaking the analyzer contract",
    );
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let text = said.clone().unwrap();
        assert!(
            text.contains("never contributed a finding with that key"),
            "{text}"
        );
        assert_eq!(draft_count(window), "Findings · 3");
        assert!(row_with(window, "Temporary note, round 1.").is_some());
    })
    .unwrap();

    run(cx, handle, "third-analyzer");
    wait_for_status(cx, handle, "failed");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 3");
    })
    .unwrap();
}

fn plugin_with_marks() -> World {
    World::bundled()
}

#[gpui_kit::test]
fn a_file_the_reviewer_unreviewed_stays_unreviewed_until_allowed_and_the_hold_survives_a_restart(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");
    open_file(cx, handle, CLEAN);
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(lane_of(window, CLEAN), "Not reviewed");
    })
    .unwrap();

    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "1 file you unreviewed was left unreviewed");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(lane_of(window, CLEAN), "Not reviewed");
        let hold = label_of(window, "proofread-coverage-hold").expect("the hold is shown");
        assert!(
            hold.starts_with("You unreviewed this; analyzers will not mark it"),
            "{hold}"
        );
        assert!(window.try_find("proofread-allow-analyzers").is_some());
    })
    .unwrap();
    assert!(
        world
            .coverage_bytes()
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("\"holds\""))
    );

    // The hold survives a restart.
    let mut restarted = cx.new_app();
    let reopened = world.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    run(&mut restarted, reopened, ANALYZER);
    wait_for_status(
        &mut restarted,
        reopened,
        "1 file you unreviewed was left unreviewed",
    );

    // Allow lets the next run mark it.
    open_file(&mut restarted, reopened, CLEAN);
    click(&mut restarted, reopened, "proofread-allow-analyzers");
    run(&mut restarted, reopened, ANALYZER);
    wait_for_status(&mut restarted, reopened, "marked 1 file reviewed");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(lane_of(window, CLEAN).starts_with("Reviewed by plugin"));
        })
        .unwrap();
}

#[gpui_kit::test]
fn the_reviewers_own_mark_ends_the_hold_and_unreviewing_their_own_mark_holds_too(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");
    open_file(cx, handle, CLEAN);
    press(cx, handle, "u");
    assert!(
        world
            .coverage_bytes()
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("\"holds\""))
    );
    // The reviewer marks it themselves: the hold ends.
    press(cx, handle, "r");
    assert!(
        !world
            .coverage_bytes()
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("\"holds\"")),
        "the reviewer's own mark ends the hold"
    );
    // Unreviewing their own mark holds as well, whatever the source was.
    open_file(cx, handle, CLEAN);
    press(cx, handle, "u");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "1 file you unreviewed was left unreviewed");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(lane_of(window, CLEAN), "Not reviewed");
    })
    .unwrap();
}

#[gpui_kit::test]
fn after_an_update_the_hold_ends_for_a_changed_file_and_stays_for_an_identical_one(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 2 files reviewed");
    for path in [CLEAN, UTIL] {
        open_file(cx, handle, path);
        press(cx, handle, "u");
    }
    // The author changes util.rs and leaves clean.rs as it was.
    update_review(cx, handle, &repository, LIB_AFTER, "fn util() { 2 }\n");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "marked 1 file reviewed");
    let said = status_line(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let text = said.clone().unwrap();
        assert!(
            text.contains("1 file you unreviewed was left unreviewed"),
            "{text}"
        );
        assert_eq!(lane_of(window, CLEAN), "Not reviewed");
        assert!(lane_of(window, UTIL).starts_with("Reviewed by plugin"));
    })
    .unwrap();
}

/// Run the example once and give the reviewer's hands something to do to it.
fn mixed_run(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 3 findings, marked 2 files reviewed");
    show_draft(cx, handle);
}

#[gpui_kit::test]
fn inspect_says_where_each_effect_of_a_run_stands_now(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    let fixme = id_of(cx, handle, "still has a FIXME");
    let todo = id_of(cx, handle, "A TODO was added");
    let summary = id_of(cx, handle, "Read ");
    edit_finding(cx, handle, &fixme, "I will write this guide myself.");
    // Leaving it out of the handoff is not touching it.
    leave_out_of_handoff(cx, handle, &todo);
    remove_finding(cx, handle, &summary);
    open_file(cx, handle, CLEAN);
    press(cx, handle, "u");
    open_file(cx, handle, UTIL);
    press(cx, handle, "r");

    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = label_of(window, "proofread-run/1").expect("a row for run 1");
        assert!(
            row.starts_with("Example analyzer (plugin dev.proofread.fixture.analyzer) · run 1 · "),
            "{row}"
        );
        assert!(row.contains("applied"), "{row}");
        assert!(row.contains("3 findings added, 2 files marked"), "{row}");
        assert!(!row.contains("undone"), "{row}");
    })
    .unwrap();
    click(cx, handle, "proofread-runs-inspect/1");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let facts = lines(window, "proofread-inspect-fact");
        assert!(facts[0].contains("Example analyzer"), "{facts:#?}");
        assert!(facts.iter().any(|fact| fact.starts_with("Ran on revisions ")), "{facts:#?}");
        assert!(facts.iter().any(|fact| fact == "Outcome: applied"), "{facts:#?}");
        let todo = effect_with(window, "A TODO was added");
        assert!(todo.contains("still as Example analyzer wrote it"), "{todo}");
        let fixme = effect_with(window, "still has a FIXME");
        assert!(fixme.contains("edited by you"), "{fixme}");
        assert!(fixme.contains("Example analyzer wrote \u{201c}docs/guide.md still has a FIXME.\u{201d}; now it says \u{201c}I will write this guide myself.\u{201d}"), "{fixme}");
        let removed = effect_with(window, "Read ");
        assert!(removed.contains("removed by you"), "{removed}");
        let unreviewed = effect_with(window, "Marked src/clean.rs");
        assert!(unreviewed.contains("unreviewed by you"), "{unreviewed}");
        let replaced = effect_with(window, "Marked src/util.rs");
        assert!(replaced.contains("replaced by your own mark"), "{replaced}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_run_recorded_without_details_loads_and_says_so_and_is_still_undone_by_attribution(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    // A record written by the release before effects were kept.
    for path in world.files_in("drafts") {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        // What the reviewer chose is kept in a file beside the draft, with no runs.
        let Some(runs) = value["runs"].as_array_mut() else {
            continue;
        };
        for run in runs {
            for key in ["effects", "updated", "withdrawn", "left", "held", "omitted"] {
                run.as_object_mut().unwrap().remove(key);
            }
        }
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    }
    let mut restarted = cx.new_app();
    let reopened = world.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    show_draft(&mut restarted, reopened);
    inspect(&mut restarted, reopened, 1);
    restarted
        .update_window(reopened, |_, window, _| {
            let details = label_of(window, "proofread-inspect-details").unwrap();
            assert!(
                details.starts_with("Details of this run were not recorded"),
                "{details}"
            );
            assert!(effects(window).len() >= 5, "{:#?}", effects(window));
        })
        .unwrap();
    preview_undo(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(lines(window, "proofread-undo-step").len(), 5);
        })
        .unwrap();
}

#[gpui_kit::test]
fn undo_run_reverses_what_is_still_the_runs_and_keeps_what_the_reviewer_touched_with_the_reason(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    let fixme = id_of(cx, handle, "still has a FIXME");
    edit_finding(cx, handle, &fixme, "I will write this guide myself.");
    open_file(cx, handle, CLEAN);
    press(cx, handle, "u");
    open_file(cx, handle, LIB);
    press(cx, handle, "r");

    inspect(cx, handle, 1);
    preview_undo(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let steps = lines(window, "proofread-undo-step");
        assert_eq!(steps.len(), 3, "{steps:#?}");
        assert!(
            steps
                .iter()
                .any(|s| s.contains("remove the finding") && s.contains("A TODO was added"))
        );
        assert!(
            steps
                .iter()
                .any(|s| s.contains("remove the mark on src/util.rs")),
            "{steps:#?}"
        );
        let kept = lines(window, "proofread-undo-kept");
        assert_eq!(kept.len(), 1, "{kept:#?}");
        assert!(
            kept.iter().any(|k| k.contains("you edited it")),
            "{kept:#?}"
        );
        let gone = lines(window, "proofread-undo-nothing-to-undo");
        assert_eq!(gone.len(), 1, "{gone:#?}");
        assert!(
            gone[0].contains("Nothing to undo: mark on src/clean.rs")
                && gone[0].contains("already removed by you"),
            "{gone:#?}"
        );
        assert!(
            !kept.iter().any(|k| k.contains("src/clean.rs")),
            "{kept:#?}"
        );
        assert!(
            label_of(window, "proofread-undo-github")
                .unwrap()
                .contains("changes nothing on GitHub")
        );
    })
    .unwrap();
    click(cx, handle, "proofread-runs-confirm");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let undone = lines(window, "proofread-inspect-undone");
        assert!(undone[0].contains("This run was undone on"), "{undone:#?}");
        assert!(
            undone
                .iter()
                .any(|l| l.contains("Undone: Removed the finding")),
            "{undone:#?}"
        );
        assert!(
            undone
                .iter()
                .any(|l| l.contains("Kept: ") && l.contains("you edited it"))
        );
        assert!(
            undone
                .iter()
                .any(|l| l.contains("Nothing to undo: mark on src/clean.rs")),
            "{undone:#?}"
        );
        assert!(
            !undone.iter().any(|l| l.starts_with("Kept: mark on")),
            "{undone:#?}"
        );
        assert!(
            label_of(window, "proofread-runs-undo").is_none()
                || label_of(window, "proofread-runs-undo")
                    .unwrap()
                    .contains("already undone")
        );
    })
    .unwrap();
    show_files(cx, handle);
    let said = status_line(cx, handle);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(row_with(window, "I will write this guide myself.").is_some());
        assert!(row_with(window, "A TODO was added").is_none());
        assert_eq!(draft_count(window), "Findings · 1");
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let total = total(window).unwrap();
        assert_eq!(total, "1 of 5 reviewed · 1 by you", "{total}");
        assert!(said.clone().unwrap().starts_with(
            "Undid run 1 of Example analyzer: removed 2 findings, removed 1 coverage mark"
        ));
        assert!(
            said.clone()
                .unwrap()
                .ends_with("Nothing on GitHub was changed.")
        );
    })
    .unwrap();
    // Once only: the run is listed as undone and Undo is not offered again.
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-run/1")
                .unwrap()
                .contains("undone on")
        );
    })
    .unwrap();
    click(cx, handle, "proofread-runs-inspect/1");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(lines(window, "proofread-inspect-undone")[0].contains("cannot be undone again"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn undoing_a_run_reverses_its_update_and_its_withdrawal_and_leaves_other_runs_alone(
    cx: &mut TestAppContext,
) {
    let repository = Repository::new();
    let world = evolving();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "updated 1 finding, withdrew 1 finding");
    show_draft(cx, handle);

    // Undoing run 1 first keeps what run 2 changed: it is run 2's now.
    inspect(cx, handle, 1);
    preview_undo(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let kept = lines(window, "proofread-undo-kept");
        assert!(kept.iter().any(|k| k.contains("run 2")), "{kept:#?}");
        assert!(kept.iter().any(|k| k.contains("already gone")), "{kept:#?}");
        assert!(lines(window, "proofread-undo-step").is_empty());
        assert!(label_of(window, "proofread-undo-nothing").is_some());
    })
    .unwrap();
    // Leave the preview without undoing run 1.
    back_to_chosen_tab(cx, handle);

    undo_run(cx, handle, 2);
    cx.update_window(handle, |_, window, _| {
        let note = row_with(window, "Round 1").expect("the earlier words are back");
        assert!(
            note.contains("Finding from Example analyzer (plugin, run 1)"),
            "{note}"
        );
        assert!(row_with(window, "Round 2").is_none());
        assert!(
            row_with(window, "Temporary note, round 1.").is_some(),
            "the withdrawn finding is back"
        );
    })
    .unwrap();
    // The restored findings are run 1's again, so run 1 can now take them.
    undo_run(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 0");
    })
    .unwrap();
}

#[gpui_kit::test]
fn undoing_one_runs_effects_leaves_another_analyzers_alone(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(
        &[Package::example().mode("evolve"), Package::second("normal")],
        &[],
    );
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    run(cx, handle, "second-analyzer");
    wait_for_status(cx, handle, "Second analyzer: added 3 findings");
    show_draft(cx, handle);
    undo_run(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 3");
        assert!(row_with(window, "Round 1").is_none());
        assert!(
            draft_rows(window)
                .iter()
                .all(|row| row.contains("Finding from Second analyzer"))
        );
    })
    .unwrap();
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(total(window).unwrap().contains("2 by Second analyzer"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn undo_works_after_an_update_a_restart_and_with_the_plugin_disabled(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    update_review(cx, handle, &repository, LIB_AFTER, "fn util() { 2 }\n");
    // Disabled: the record carries the title.
    click(
        cx,
        handle,
        &format!("proofread-plugin-unload/{ANALYZER_PLUGIN}"),
    );
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
    })
    .unwrap();
    settle_frames(cx, handle);

    let mut restarted = cx.new_app();
    let reopened = world.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    show_draft(&mut restarted, reopened);
    inspect(&mut restarted, reopened, 1);
    restarted
        .update_window(reopened, |_, window, _| {
            let earlier = effect_with(window, "Marked src/util.rs");
            assert!(
                earlier.contains("still standing") || earlier.contains("earlier change"),
                "{earlier}"
            );
        })
        .unwrap();
    preview_undo(&mut restarted, reopened);
    click(&mut restarted, reopened, "proofread-runs-confirm");
    settle_until(&mut restarted, reopened, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    show_files(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(total(window).is_none_or(|text| !text.contains("Example analyzer")));
        })
        .unwrap();
    show_draft(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(draft_rows(window).is_empty(), "{:#?}", draft_rows(window));
        })
        .unwrap();
    let text = world.draft_text();
    assert!(text.contains("\"undone\""), "{text}");
}

#[gpui_kit::test]
fn undoing_with_coverage_off_removes_the_runs_marks_and_says_exactly_that(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    world.prefer("off");
    let (mut off, handle) = world.restart(cx);
    let cx = &mut off;
    inspect(cx, handle, 1);
    preview_undo(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let off = label_of(window, "proofread-undo-off").expect("the preview says coverage is off");
        assert!(
            off.starts_with("Coverage is off. 2 marks this run made will be removed"),
            "{off}"
        );
    })
    .unwrap();
    click(cx, handle, "proofread-runs-confirm");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let undone = lines(window, "proofread-inspect-undone");
        assert!(
            undone
                .iter()
                .any(|l| l.contains("Coverage is off, so you will not see these marks go")),
            "{undone:#?}"
        );
    })
    .unwrap();
    show_files(cx, handle);
    world.prefer("manual");
    let (mut on, handle) = world.restart(cx);
    let cx = &mut on;
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window),
            None,
            "the undone run left no mark, so there is no total to show"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sent_finding_is_kept_by_an_undo_which_changes_nothing_on_github(cx: &mut TestAppContext) {
    // Sending a review waits for the service on a thread of its own, which
    // wakes this window's task; the test scheduler accepts a wake from another
    // thread once parking is allowed, as for any test that mixes in real I/O.
    cx.executor().allow_parking();
    let github = GitHub::serving([pull_request()]);
    let world = World::bundled().serving(&github);
    let (handle, view) = world.open_view(cx);
    connect_account(cx, &view);
    open_pull_request(cx, handle);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings, marked 1 file reviewed");
    show_draft(cx, handle);
    // Only the TODO goes to GitHub; the other finding stays private.
    let read = id_of(cx, handle, "Read ");
    leave_out_of_github(cx, handle, &read);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    click(cx, handle, "proofread-finish-verdict/comment");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    press(cx, handle, "escape");
    let received = github.received().len();
    let publications: Vec<_> = world
        .files_in("publications")
        .into_iter()
        .map(|path| (path.clone(), std::fs::read(path).unwrap()))
        .collect();
    assert!(!publications.is_empty());

    inspect(cx, handle, 1);
    preview_undo(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let kept = lines(window, "proofread-undo-kept");
        let sent = kept
            .iter()
            .find(|line| line.contains("A TODO was added"))
            .unwrap_or_else(|| panic!("the sent finding is kept: {kept:#?}"));
        assert!(sent.contains("kept, sent to GitHub on "), "{sent}");
        assert!(
            sent.contains("; undoing a run changes nothing on GitHub"),
            "{sent}"
        );
        for word in [
            "retract",
            "unsent",
            "deleted from GitHub",
            "withdrawn from GitHub",
        ] {
            assert!(!sent.contains(word), "{sent}");
        }
    })
    .unwrap();
    click(cx, handle, "proofread-runs-confirm");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(row_with(window, "A TODO was added").is_some());
        assert!(
            row_with(window, "Read ").is_none(),
            "the untouched one went"
        );
    })
    .unwrap();
    assert_eq!(
        github.received().len(),
        received,
        "the endpoint heard nothing more"
    );
    for (path, bytes) in publications {
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "publication records are untouched"
        );
    }
}

#[gpui_kit::test]
fn the_keyboard_alone_opens_the_runs_inspects_one_and_undoes_it(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .try_find(format!("proofread-analyzer-run/{ANALYZER}"))
                .and_then(|e| e.focused()),
            Some(true),
            "the keyboard starts on the first analyzer's Run"
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-runs-inspect/1")
    })
    .unwrap();
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
    // Enter opens the preview, which asks; Tab reaches Cancel, which backs out.
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-undo-will-heading").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-runs-cancel")
    })
    .unwrap();
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 3", "nothing undone");
    })
    .unwrap();
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-undo-will-heading").is_some()
    });
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-inspect-undone/0").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(draft_count(window), "Findings · 0");
    })
    .unwrap();
}

fn runs_view_fits_at(
    cx: &mut TestAppContext,
    size: impl FnOnce(&mut TestAppContext) -> gpui_kit::Size<gpui_kit::Pixels>,
) {
    let repository = Repository::new();
    let world = plugin_with_marks();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    mixed_run(cx, handle);
    let size = size(cx);
    cx.simulate_window_resize(handle, size);
    settle_frames(cx, handle);
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        for id in [
            format!("proofread-analyzer-run/{ANALYZER}"),
            "proofread-runs-inspect/1".to_owned(),
        ] {
            assert!(reachable(window, &id), "{id} at {size:?}");
        }
    })
    .unwrap();
    click(cx, handle, "proofread-runs-inspect/1");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-inspect-effects-heading")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        for id in ["proofread-runs-back", "proofread-runs-undo"] {
            assert!(reachable(window, id), "{id} at {size:?}");
        }
    })
    .unwrap();
    preview_undo(cx, handle);
    cx.update_window(handle, |_, window, _| {
        for id in ["proofread-runs-cancel", "proofread-runs-confirm"] {
            assert!(reachable(window, id), "{id} at {size:?}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_runs_view_fits_at_1366_by_768(cx: &mut TestAppContext) {
    runs_view_fits_at(cx, |_| {
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.))
    });
}

// ---------------------------------------------------------------------------
// Plugin views leave the diff its room
// ---------------------------------------------------------------------------

/// The analyzer and the text viewer, each drawing a view, loaded together.
fn world_with_two_plugin_views() -> World {
    let world = World::new(&[Package::example()], &[]);
    copy_directory(
        &workspace_dir("fixtures/text-viewer-plugin"),
        &world.dir.path().join("bundled/text-viewer-plugin"),
    );
    world
}

fn plugin_views_leave_the_diff_its_room_at(
    cx: &mut TestAppContext,
    size: impl FnOnce(&mut TestAppContext) -> gpui_kit::Size<gpui_kit::Pixels>,
) {
    let world = world_with_two_plugin_views();
    let repository = Repository::new();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    let size = size(cx);
    cx.simulate_window_resize(handle, size);
    settle_frames(cx, handle);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added");
    cx.update_window(handle, |_, window, _| {
        let pane = window.find("proofread-main-area").bounds();
        let slot = window.find("proofread-plugin-slot").bounds();
        let diff = window.find("proofread-comparison-region").bounds();
        let body = pane.size.height;
        assert!(
            diff.size.height * 2. >= body - gpui_kit::px(5.),
            "the comparison region keeps half the pane's body at {size:?}: {:?} of {:?}",
            diff.size.height,
            body
        );
        assert!(
            window.try_find("proofread-coverage-strip").is_none(),
            "no coverage strip takes the diff's room"
        );
        assert!(
            slot.top() >= diff.bottom() - gpui_kit::px(1.),
            "the plugin views sit below the diff at {size:?}: {slot:?} {diff:?}"
        );
        assert!(
            slot.bottom() <= pane.bottom() + gpui_kit::px(1.),
            "{slot:?} {pane:?}"
        );
        // The views together keep to the slot's bound whatever the window, and
        // the diff keeps half the pane's body (above). The bound used to be
        // checked as a third of the pane, which held only while the pane had the
        // height the review header now takes.
        assert!(
            slot.size.height
                <= proofread_extensions::PLUGIN_SLOT_HEIGHT.to_pixels(window.rem_size())
                    + gpui_kit::px(1.),
            "the plugin views together keep to a bounded share at {size:?}: {slot:?} of {pane:?}"
        );
        for (id, name) in [
            (ANALYZER_PLUGIN, "Example analyzer"),
            ("dev.proofread.example.text-viewer", "Example text viewer"),
        ] {
            let header = window
                .find(format!("proofread-plugin-view-header/{id}"))
                .bounds();
            assert!(
                header.top() >= slot.top() - gpui_kit::px(1.)
                    && header.bottom() <= slot.bottom() + gpui_kit::px(1.),
                "{name}'s header is inside its slot: {header:?} {slot:?}"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn two_plugin_views_leave_the_diff_half_the_pane_at_1366_by_768(cx: &mut TestAppContext) {
    plugin_views_leave_the_diff_its_room_at(cx, |_| {
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.))
    });
}

#[gpui_kit::test]
fn two_plugin_views_leave_the_diff_half_the_pane_at_the_minimum_window(cx: &mut TestAppContext) {
    plugin_views_leave_the_diff_its_room_at(cx, |cx| {
        cx.update(|cx| proofread::min_window_size(cx))
    });
}

// ---------------------------------------------------------------------------
// The Plugin runs view in the list column
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn the_more_menu_shows_a_run_that_is_going_and_a_result_not_yet_seen(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs")
        );
        assert!(window.try_find("proofread-list-more-mark").is_none());
    })
    .unwrap();

    hold(cx, handle);
    run(cx, handle, ANALYZER);
    show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs. 1 plugin run running"),
            "the menu says in words that a run is going"
        );
        assert_eq!(
            label_of(window, "proofread-list-more-mark").as_deref(),
            Some("1 · 1 plugin run running"),
            "and carries a count, with the words in its name"
        );
        assert!(
            window.try_find("proofread-analyzer-status").is_none(),
            "nothing about the run is above the diff or in the Files tab"
        );
    })
    .unwrap();

    toggle_hold(cx, handle);
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-list-more").as_deref()
            == Some("More: plugin runs. 1 plugin run result not seen")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            label_of(window, "proofread-list-more-mark").as_deref(),
            Some("1 · 1 plugin run result not seen")
        );
        // The menu's own entry carries the same count.
        window.click("proofread-list-more", cx);
        window.render_frame(cx);
        assert!(
            window
                .find_all_by_label("Plugin runs · 1")
                .iter()
                .any(|entry| entry.visible()),
            "the Plugin runs entry says how many"
        );
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();

    // Looking at the view is seeing the result.
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            status(window).is_some_and(|text| text.contains("added 3 findings")),
            "the line says what the run did"
        );
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs")
        );
        assert!(window.try_find("proofread-list-more-mark").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_more_menu_opens_the_view_and_a_failure_in_it_is_an_alert(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[Package::example().mode("throw")], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-more", cx);
        window.render_frame(cx);
        window.within("popup-menu").click(0usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-analyzers").is_some()
    });
    click(cx, handle, &format!("proofread-analyzer-run/{ANALYZER}"));
    settle_until(cx, handle, |window| {
        status(window).is_some_and(|text| text.contains("failed"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-analyzer-status").role(),
            Some(Role::Alert),
            "a failure is announced as an alert, in words"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_view_says_where_plugins_are_managed_when_no_analyzer_is_available(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = World::new(&[], &[]);
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    open_analyzers(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-analyzers-none").expect("a line saying so");
        assert!(said.starts_with("No analyzer is available."), "{said}");
        assert!(
            said.contains("Plugins") && said.contains("command palette"),
            "{said}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_view_lists_the_runs_newest_first_under_the_analyzers(cx: &mut TestAppContext) {
    let repository = Repository::new();
    let world = evolving();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "added 2 findings");
    run(cx, handle, ANALYZER);
    wait_for_status(cx, handle, "updated 1 finding, withdrew 1 finding");
    open_runs(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let analyzer = window
            .find(format!("proofread-analyzer/{ANALYZER}"))
            .bounds();
        let newest = window.find("proofread-run/2").bounds();
        let oldest = window.find("proofread-run/1").bounds();
        assert!(
            analyzer.bottom() <= newest.top() && newest.bottom() <= oldest.top(),
            "the analyzers, then the newest run, then the older: {analyzer:?} {newest:?} {oldest:?}"
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// The Plugin runs view in a narrow window
// ---------------------------------------------------------------------------

/// Let the Kit's sheet finish sliding in: its controls are on screen only then.
fn slide_in(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..4 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
    }
}

fn plugin_runs_view_fits_at(cx: &mut TestAppContext, base_font: f32) {
    let repository = Repository::new();
    let world = World::bundled();
    let handle = world.open(cx);
    review_topic(cx, handle, &repository);
    cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(base_font))
    });
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-list-column").is_none(),
            "the window is narrow: the list column has given way"
        );
    })
    .unwrap();
    // The way in is the bar's overflow menu.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-narrow-overflow", cx);
        window.render_frame(cx);
        let entry = window
            .find_all_by_label("Plugin runs")
            .into_iter()
            .find(|entry| entry.visible())
            .expect("Plugin runs is in the overflow menu");
        let center = entry.bounds().center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .unwrap();
    slide_in(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            reachable(window, &format!("proofread-analyzer-run/{ANALYZER}")),
            "the Run button is on screen at {minimum:?}"
        );
    })
    .unwrap();
    click(cx, handle, &format!("proofread-analyzer-run/{ANALYZER}"));
    settle_until(cx, handle, |window| {
        status(window).is_some_and(|text| text.contains("added"))
    });
    slide_in(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            reachable(window, "proofread-analyzer-status"),
            "the status line is on screen at {minimum:?}"
        );
        assert!(
            reachable(window, &format!("proofread-analyzer-run/{ANALYZER}")),
            "and so is the Run button"
        );
        let list = window.find("proofread-list-column").bounds();
        assert!(
            list.right() <= window.viewport_size().width,
            "the view lies inside the window: {list:?}"
        );
    })
    .unwrap();
    // Esc gives the diff the window and the keyboard back.
    press(cx, handle, "escape");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-plugin-runs-tab").is_none());
        assert_eq!(window.find("proofread-main-area").focused(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_plugin_runs_view_fits_at_the_minimum_window_from_the_overflow_menu(cx: &mut TestAppContext) {
    plugin_runs_view_fits_at(cx, 15.);
}

#[gpui_kit::test]
fn the_plugin_runs_view_fits_at_the_minimum_window_zoomed(cx: &mut TestAppContext) {
    plugin_runs_view_fits_at(cx, 20.);
}
