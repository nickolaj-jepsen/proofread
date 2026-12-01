//! Shared setup and observations for tests that run several plugin packages in
//! one review through the production window.
//!
//! The packages are the repository's real ones: the bundled directory is the
//! checkout's `plugins/`, and manually installed packages are copies of the
//! checkout's `fixtures/` placed in a temporary plugin directory. GitHub is the
//! local helper in [`super::github`]; nothing here reaches the network.

#![allow(dead_code)] // Not every helper has a caller today.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

use super::github::{PrFile, PullRequest};

pub const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
pub const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
pub const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
pub const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";

pub const GITHUB_ID: &str = "dev.proofread.github";
pub const MARKDOWN_ID: &str = "dev.proofread.markdown-handoff";

/// The pull request every composition test reviews: `src/lib.rs` (modified)
/// first, then `docs/notes.md` (added).
pub fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: Some("Opens a pull request without a clone."),
        base_ref: "main",
        base_sha: BASE_SHA,
        head_ref: "pr-reader",
        head_sha: HEAD_SHA,
        merge_base_sha: MERGE_BASE_SHA,
        files: vec![
            PrFile {
                path: "src/lib.rs",
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn one() {}\nfn two_reader() {}\n"),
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

/// Temporary plugin, data and state directories.
pub struct Environment {
    pub directory: tempfile::TempDir,
    api: String,
    bundled: Option<PathBuf>,
    forge_api: Vec<(String, String)>,
}

/// One row of the documented examples table: a package, the contract pages
/// it points at, and the contributions the docs say it registers.
pub struct DocumentedExample {
    pub package: String,
    pub pages: Vec<String>,
    /// `(kind, id)`, for example `("comparison-tool", "line-stats")`.
    pub registers: Vec<(String, String)>,
}

/// The examples `docs/plugins/README.md` names.
pub fn documented_examples() -> Vec<DocumentedExample> {
    let readme = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugins/README.md"),
    )
    .expect("the contract index exists");
    let mut rows = Vec::new();
    for line in readme.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() != 5
            || !(cells[1].starts_with("`fixtures/") || cells[1].starts_with("`plugins/"))
        {
            continue;
        }
        rows.push(DocumentedExample {
            package: cells[1].trim_matches('`').to_owned(),
            pages: cells[2]
                .split(',')
                .map(|page| page.trim().to_owned())
                .collect(),
            registers: cells[3]
                .split('`')
                .skip(1)
                .step_by(2)
                .map(|entry| {
                    let (kind, id) = entry.split_once(':').expect("kind:id");
                    (kind.to_owned(), id.to_owned())
                })
                .collect(),
        });
    }
    rows
}

impl Environment {
    /// Bundled plugins are the checkout's own; GitHub's requests go to `api`.
    pub fn new(api: String) -> Self {
        Self {
            directory: tempfile::tempdir().expect("temporary directory"),
            api,
            bundled: None,
            forge_api: Vec::new(),
        }
    }

    /// Install copies of these fixture packages manually.
    pub fn with_manual(self, fixtures: &[&str]) -> Self {
        for name in fixtures {
            copy_directory(
                &fixture(name),
                &self.directory.path().join("plugins").join(name),
            );
        }
        self
    }

    /// Install copies of the checkout's own first-party packages **manually**,
    /// as any author's package is installed, with no bundled directory at all.
    pub fn with_first_party_installed_manually(self, packages: &[&str]) -> Self {
        for name in packages {
            copy_directory(
                &bundled_plugins().join(name),
                &self.directory.path().join("plugins").join(name),
            );
        }
        self.without_bundled()
    }

    /// A bundled directory with nothing in it: no first-party plugin loads.
    pub fn without_bundled(mut self) -> Self {
        let empty = self.directory.path().join("no-bundled");
        std::fs::create_dir_all(&empty).expect("create an empty bundled directory");
        self.bundled = Some(empty);
        self
    }

    /// Change a manually installed package's script (see [`rewrite_script`]).
    pub fn with_manual_changed(self, fixture: &str, from: &str, to: &str) -> Self {
        rewrite_script(
            &self.directory.path().join("plugins").join(fixture),
            from,
            to,
        );
        self
    }

    /// Bundle a copy of the checkout's plugins, changed by `change`.
    pub fn with_bundled_changed(mut self, change: impl FnOnce(&Path)) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        change(&bundled);
        self.bundled = Some(bundled);
        self
    }

    /// Send a provider's requests to another endpoint.
    pub fn with_forge_api(mut self, provider: &str, api: &str) -> Self {
        self.forge_api.push((provider.to_owned(), api.to_owned()));
        self
    }

    pub fn sources(&self) -> ExtensionSources {
        let root = self.directory.path();
        let mut sources = ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(self.bundled.clone().unwrap_or_else(bundled_plugins))
            .with_forge_api_base("github", self.api.clone());
        for (provider, api) in &self.forge_api {
            sources = sources.with_forge_api_base(provider.clone(), api.clone());
        }
        sources
    }

    pub fn state_dir(&self) -> PathBuf {
        self.directory.path().join("state")
    }

    /// Every file of the review's durable state (drafts with their selections,
    /// coverage and publications), by path relative to the state directory.
    /// The workspace file is excluded: it records reading position, which moves
    /// as the reviewer reads.
    pub fn review_files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        for sub in ["drafts", "coverage", "publications"] {
            let dir = self.state_dir().join(sub);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    files.insert(
                        format!("{sub}/{}", entry.file_name().to_string_lossy()),
                        std::fs::read(entry.path()).expect("read a review file"),
                    );
                }
            }
        }
        files
    }
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

pub fn bundled_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

pub fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a directory");
    for entry in std::fs::read_dir(from).expect("read the directory") {
        let entry = entry.expect("directory entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a file");
        }
    }
}

/// Open the production window with state on disk.
pub fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let store = proofread::StateStore::at(environment.state_dir().join("workspace.json"));
    let (handle, view) = cx
        .update(|cx| proofread::open_with_state(environment.sources(), Some(store), cx))
        .expect("open the production Proofread window");
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

/// Run queued work and frames until `done` observes the expected state.
pub fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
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
    panic!("the workspace did not reach the expected state");
}

/// Press `key`, let queued work run, and draw the window.
pub fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

pub fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.input(text, cx);
        window.render_frame(cx);
    })
    .expect("type");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Click the element `id` with the pointer.
pub fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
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

pub fn label_of(window: &gpui_kit::Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

/// Whether an element with exactly this label is on screen.
pub fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

pub fn visible(window: &gpui_kit::Window, id: &str) -> bool {
    window
        .try_find(id.to_owned())
        .is_some_and(|element| element.visible())
}

pub fn labels_of(window: &gpui_kit::Window, role: Role) -> Vec<String> {
    window
        .find_all_by_role(role)
        .into_iter()
        .filter(|element| element.visible())
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

/// The row of the draft that holds `words`.
pub fn row_with(window: &gpui_kit::Window, words: &str) -> String {
    super::finding_rows(window)
        .into_iter()
        .map(|(_, label)| label)
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a row of the Findings tab holding {words:?}"))
}

/// Both ticks of a finding as Finish review shows them, `(GitHub, handoff)`: the
/// panel is opened to look, and closed again.
pub fn ticks_of(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    id: &str,
) -> (Option<bool>, Option<bool>) {
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    let github = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-tick/{id}"))
                .and_then(|tick| tick.checked())
        })
        .unwrap();
    begin_handoff(cx, handle);
    let handoff = cx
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
    (github, handoff)
}

/// The text in the handoff side's preview field, exactly.
pub fn preview_of(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

/// Open the pull request by URL, as a reviewer types it.
pub fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    open_review_at(cx, handle, PR_URL);
}

/// Open the review a provider supplies for this address, as a reviewer types it.
pub fn open_review_at(cx: &mut TestAppContext, handle: AnyWindowHandle, url: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-p", cx);
        window.render_frame(cx);
        window.input(url, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-finding-menu").is_some()
    });
}

/// Write a private finding on the first changed line of the file on show.
pub fn write_line(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    press(cx, handle, "c");
    type_text(cx, handle, words);
    press(cx, handle, "ctrl-enter");
}

/// Show the findings: open the Findings tab, as a reviewer does.
pub fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| super::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

/// Open Finish review on its Agent handoff side from the palette and wait for
/// it.
pub fn begin_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    super::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
}

/// Open the plugin sheet.
pub fn open_sheet(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    super::run_command_via(cx, handle, "Plugins");
}

/// Close the plugin sheet.
pub fn close_sheet(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click(cx, handle, "plugins-close");
}

/// Scroll the sheet's list until the row's button is reachable, then press it.
fn press_in_sheet(cx: &mut TestAppContext, handle: AnyWindowHandle, button: String) {
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..12 {
            let footer = window.find("plugins-close").bounds().top();
            if window
                .try_find(button.clone())
                .is_some_and(|b| b.visible() && b.bounds().bottom() + gpui_kit::px(24.) < footer)
            {
                break;
            }
            window.scroll(
                "plugins-list",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-200.),
                )),
                cx,
            );
            window.render_frame(cx);
        }
        window.click(button, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

/// Approve (or, for a bundled package, load) a package through the sheet.
pub fn load_in_sheet(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    open_sheet(cx, handle);
    press_in_sheet(cx, handle, format!("plugin-approve-{id}"));
    close_sheet(cx, handle);
}

/// Disable (unload) a package through the sheet.
pub fn disable_in_sheet(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    open_sheet(cx, handle);
    press_in_sheet(cx, handle, format!("plugin-unload-{id}"));
    close_sheet(cx, handle);
}

/// Make the host answer from this plugin's own source: replaces `from` with
/// `to` in a copied package's script, failing if `from` is not there.
pub fn rewrite_script(package: &Path, from: &str, to: &str) {
    let main = package.join("main.js");
    let source = std::fs::read_to_string(&main).expect("the package script");
    assert!(source.contains(from), "the script holds {from:?}");
    std::fs::write(&main, source.replace(from, to)).expect("write the changed script");
}

/// Connect an account to a forge provider, as the account dialog does.
pub fn connect_account(
    cx: &mut TestAppContext,
    view: &Entity<proofread::Proofread>,
    provider: &str,
) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.connect_forge_account(provider, "ghp_exampleAccessToken0123456789")
        })
    })
    .expect("keep the account");
}
