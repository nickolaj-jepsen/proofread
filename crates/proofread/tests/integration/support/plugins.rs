#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_github_standin::{PrFile, PullRequest};

pub const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
pub const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
pub const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
pub const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";

pub const GITHUB_ID: &str = "dev.proofread.github";
pub const MARKDOWN_ID: &str = "dev.proofread.markdown-handoff";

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

pub struct Environment {
    pub directory: tempfile::TempDir,
    api: String,
    bundled: Option<PathBuf>,
    forge_api: Vec<(String, String)>,
}

pub const EXAMPLES: &[(&str, &[&str])] = &[
    (
        "fixtures/forge-example-plugin",
        &["forge-provider:example-forge"],
    ),
    ("plugins/github", &["forge-provider:github"]),
    ("fixtures/text-viewer-plugin", &["file-viewer:line-stats"]),
    (
        "fixtures/grouping-plugin",
        &["grouping-provider:review-groups"],
    ),
    (
        "fixtures/review-tools-plugin",
        &[
            "file-filter:tests-only",
            "file-filter:docs-only",
            "finding-action:mark-as-nit",
            "finding-action:copy-as-todo",
        ],
    ),
    ("fixtures/analyzer-plugin", &["analyzer:example-analyzer"]),
    ("plugins/markdown-handoff", &["handoff-format:markdown"]),
    ("plugins/lockfiles", &["file-viewer:packages"]),
    ("plugins/notebooks", &["file-viewer:cells"]),
    ("plugins/translations", &["file-viewer:strings"]),
    (
        "fixtures/file-viewer-plugin",
        &["file-viewer:settings-keys"],
    ),
    ("fixtures/settings-plugin", &["handoff-format:settings"]),
];

impl Environment {
    pub fn new(api: String) -> Self {
        Self {
            directory: tempfile::tempdir().expect("temporary directory"),
            api,
            bundled: None,
            forge_api: Vec::new(),
        }
    }

    pub fn with_manual(self, fixtures: &[&str]) -> Self {
        for name in fixtures {
            copy_directory(
                &fixture(name),
                &self.directory.path().join("plugins").join(name),
            );
        }
        self
    }

    pub fn with_first_party_installed_manually(self, packages: &[&str]) -> Self {
        for name in packages {
            copy_directory(
                &bundled_plugins().join(name),
                &self.directory.path().join("plugins").join(name),
            );
        }
        self.without_bundled()
    }

    pub fn without_bundled(mut self) -> Self {
        let empty = self.directory.path().join("no-bundled");
        std::fs::create_dir_all(&empty).expect("create an empty bundled directory");
        self.bundled = Some(empty);
        self
    }

    pub fn with_manual_changed(self, fixture: &str, from: &str, to: &str) -> Self {
        rewrite_script(
            &self.directory.path().join("plugins").join(fixture),
            from,
            to,
        );
        self
    }

    pub fn with_bundled_changed(mut self, change: impl FnOnce(&Path)) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        change(&bundled);
        self.bundled = Some(bundled);
        self
    }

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

pub fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let store = proofread::StateStore::at(environment.state_dir().join("workspace.json"));
    let (handle, view) =
        super::open_app(cx, super::Entry::State(environment.sources(), Some(store)));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

pub fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut wait = std::time::Duration::from_millis(1);
    let max_wait = std::time::Duration::from_millis(10);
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
        std::thread::sleep(wait);
        wait = (wait * 2).min(max_wait);
    }
    panic!("the workspace did not reach the expected state");
}

/// What a plugin's viewer or a picture says of a file, under its heading.
pub fn card_of(window: &gpui_kit::Window, path: &str) -> Option<String> {
    label_of(window, &format!("proofread-file-view/{path}"))
}

pub fn wait_for_card(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &str, wanted: &str) {
    let mut last = None;
    settle_until(cx, handle, |window| {
        let card = card_of(window, path);
        if card != last {
            println!("{path}: {card:?}");
        }
        last = card;
        last.as_deref() == Some(wanted)
    });
}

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

pub fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    super::find_all_by_name(window, label)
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
        .filter_map(|element| super::name(&element).map(str::to_owned))
        .collect()
}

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

pub fn preview_of(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

pub fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    open_review_at(cx, handle, PR_URL);
}

pub fn open_review_at(cx: &mut TestAppContext, handle: AnyWindowHandle, url: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(url, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-write-finding").is_some()
    });
}

pub fn write_line(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    press(cx, handle, "c");
    type_text(cx, handle, words);
    press(cx, handle, "secondary-enter");
}

pub fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| super::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

pub fn begin_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    super::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
}

fn in_window(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    act: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        act(window, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

pub fn approve_plugin(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    in_window(cx, handle, |window, cx| {
        super::approve_plugin(window, cx, id)
    });
}

#[track_caller]
pub fn turn_off_plugin(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    id: &str,
    asked: super::Asked,
) {
    in_window(cx, handle, |window, cx| {
        super::turn_off_on_page(window, cx, id, asked)
    });
}

pub fn rewrite_script(package: &Path, from: &str, to: &str) {
    let main = package.join("main.js");
    let source = std::fs::read_to_string(&main).expect("the package script");
    assert!(source.contains(from), "the script holds {from:?}");
    std::fs::write(&main, source.replace(from, to)).expect("write the changed script");
}

pub fn connect_account(
    cx: &mut TestAppContext,
    view: &Entity<proofread::Proofread>,
    provider: &str,
) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.keep_forge_account_unchecked(provider, "ghp_exampleAccessToken0123456789")
        })
    })
    .expect("keep the account");
}
