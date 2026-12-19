use crate::support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_sample::SampleReview;

const VIEWER_ID: &str = "dev.proofread.fixture.viewer";
const GROUPING_ID: &str = "dev.proofread.fixture.grouping";
const TOOL: &str = "size-view";

/// The sample commit whose comparison carries only the structured record.
const RECORD_COMMIT: usize = 6;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new(names: &[&str]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-side-by-side-{}-{}",
            process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let plugins = base.join("plugins");
        fs::create_dir_all(&plugins).expect("create the temporary plugin directory");
        for name in names {
            copy_directory(&fixture(name), &plugins.join(name));
        }
        Self { base }
    }

    fn with_bundled(bundled: &[&str], manual: &[&str]) -> Self {
        let fixtures = Self::new(manual);
        for name in bundled {
            copy_directory(&fixture(name), &fixtures.base.join("bundled").join(name));
        }
        fixtures
    }

    fn sources(&self) -> ExtensionSources {
        let sources = ExtensionSources::at(self.base.join("plugins"), self.base.join("data"));
        if self.base.join("bundled").is_dir() {
            sources.with_bundled_dir(self.base.join("bundled"))
        } else {
            sources
        }
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn copy_directory(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create a fixture directory");
    for entry in fs::read_dir(from).expect("read the fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy a fixture file");
        }
    }
}

fn open(
    cx: &mut TestAppContext,
    fixtures: &Fixtures,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    support::open_app(cx, support::Entry::Sources(fixtures.sources()))
}

fn render(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    window.render_frame(cx);
}

fn record_comparison_id() -> String {
    SampleReview::new().commits()[RECORD_COMMIT]
        .comparison()
        .id()
        .to_string()
}

fn open_record_with(cx: &mut TestAppContext, handle: AnyWindowHandle, approve: &[&str]) {
    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        support::run_command(window, cx, "Open sample review");
        render(window, cx);
        window.click(
            format!("proofread-commit-row/{}", record_comparison_id()),
            cx,
        );
        render(window, cx);
        for id in approve {
            support::approve_plugin(window, cx, id);
        }
        render(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn select_viewer_tool(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{TOOL}"), cx);
        render(window, cx);
    })
    .unwrap();
}

fn visible_summary(window: &gpui_kit::Window) -> Option<String> {
    let summary = window.try_find("proofread-plugin-comparison-summary")?;
    summary
        .visible()
        .then(|| summary.label().unwrap_or_default().to_string())
}

#[gpui_kit::test]
fn a_viewer_and_a_grouping_package_work_in_the_same_review(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["viewer-plugin", "grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    open_record_with(cx, handle, &[GROUPING_ID, VIEWER_ID]);

    select_viewer_tool(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let summary = visible_summary(window).expect("the viewer's result is shown");
        assert!(
            summary.contains("viewer revision 1") && summary.contains("bytes"),
            "the viewer package computed the result: {summary}"
        );
        assert!(
            window.find("proofread-groups").visible(),
            "the review outline is shown"
        );
        let row = window.find("proofread-group-row/record");
        assert!(row.visible(), "the grouping package's groups are listed");
        assert_eq!(row.label(), Some("Review record"));
        assert_eq!(
            window.find("proofread-plugin-slot").role(),
            Some(Role::Region)
        );
    })
    .unwrap();
}

fn unload(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str, asked: support::Asked) {
    cx.update_window(handle, |_, window, cx| {
        support::turn_off_from_band(window, cx, id, asked);
        render(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn disabling_the_viewer_leaves_the_grouping_package_usable(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["viewer-plugin", "grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    open_record_with(cx, handle, &[GROUPING_ID, VIEWER_ID]);
    select_viewer_tool(cx, handle);
    unload(cx, handle, VIEWER_ID, support::Asked::Yes);

    cx.update_window(handle, |_, window, cx| {
        assert!(
            visible_summary(window).is_none(),
            "the viewer's output is gone with the viewer"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{TOOL}"))
                .is_none(),
            "its tool is no longer offered"
        );
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "the built-in comparison is the only one left"
        );
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window
                .try_find(format!("proofread-plugin-view/{VIEWER_ID}"))
                .is_none(),
            "its view left the plugin region"
        );
        assert!(
            window
                .find(format!("proofread-plugin-view/{GROUPING_ID}"))
                .visible(),
            "the grouping package's view stays"
        );
        let row = window.find("proofread-group-row/record");
        assert!(row.visible(), "its groups are still listed");
        window.click("proofread-group-row/record", cx);
        render(window, cx);
        let first_with_record = SampleReview::new()
            .commits()
            .iter()
            .find(|commit| {
                commit
                    .comparison()
                    .files()
                    .iter()
                    .any(|file| file.path() == proofread_sample::REVIEW_RECORD_PATH)
            })
            .expect("the sample carries the record")
            .comparison()
            .id()
            .to_string();
        assert_eq!(
            window
                .find(format!("proofread-commit-row/{first_with_record}"))
                .selected(),
            Some(true),
            "its groups still navigate the review"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn disabling_the_grouping_package_leaves_the_viewer_usable(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["viewer-plugin", "grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    open_record_with(cx, handle, &[GROUPING_ID, VIEWER_ID]);
    select_viewer_tool(cx, handle);
    unload(cx, handle, GROUPING_ID, support::Asked::No);

    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-group-row/record").is_none(),
            "the groups are gone with the grouping package"
        );
        assert!(
            window.try_find("proofread-groups").is_none(),
            "no outline claims groups nobody provides"
        );
        let summary = visible_summary(window).expect("the viewer's result stays on screen");
        assert!(summary.contains("viewer revision 1"), "{summary}");
        assert!(
            window
                .find(format!("proofread-plugin-view/{VIEWER_ID}"))
                .visible(),
            "the viewer's view stays"
        );
    })
    .unwrap();
}

fn open_page(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        support::open_plugin_page(window, cx, id);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_manually_installed_plugin_carries_a_broad_access_trust_warning_before_it_runs(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["viewer-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    open_page(cx, handle, VIEWER_ID);

    cx.update_window(handle, |_, window, _| {
        let says = |part: &str| support::plugin_page_says(window, part, VIEWER_ID);
        let trust = says("trust").expect("the trust decision in plain words");
        assert!(
            trust.contains("not sandboxed") && trust.contains("review data"),
            "no sandbox or granular-grant promise: {trust}"
        );
        assert!(
            says("identity").is_some_and(|words| words.starts_with("Installed by you")),
            "the page says where the plugin came from"
        );
        assert!(
            window
                .find(format!("proofread-plugin-approve/{VIEWER_ID}"))
                .visible(),
            "running it takes an explicit approval"
        );
        assert!(
            window
                .find(format!("proofread-plugin-deny/{VIEWER_ID}"))
                .visible()
        );
        assert_eq!(
            says("provides").as_deref(),
            Some("Only its code says, and it is not loaded.")
        );
    })
    .unwrap();

    cx.update(|cx| {
        assert!(
            view.read(cx).extensions().read(cx).loaded().is_none(),
            "nothing of a manually installed plugin runs before approval"
        );
    });
}

#[gpui_kit::test]
fn a_bundled_plugin_runs_without_a_prompt_beside_a_manually_installed_one(cx: &mut TestAppContext) {
    let fixtures = Fixtures::with_bundled(&["grouping-plugin"], &["viewer-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        support::run_command(window, cx, "Open sample review");
        render(window, cx);
        assert!(
            window.find("proofread-group-row/record").visible(),
            "a bundled plugin's groups need no approval"
        );
    })
    .unwrap();
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(
            host.loaded_plugins()
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            [GROUPING_ID],
            "the manually installed plugin did not run"
        );
    });

    open_page(cx, handle, GROUPING_ID);
    cx.update_window(handle, |_, window, cx| {
        let says = |window: &gpui_kit::Window, part: &str, id: &str| {
            support::plugin_page_says(window, part, id)
        };
        assert!(
            says(window, "identity", GROUPING_ID)
                .is_some_and(|words| words.starts_with("Bundled with Proofread"))
        );
        assert!(
            says(window, "approve", GROUPING_ID).is_none()
                && says(window, "deny", GROUPING_ID).is_none(),
            "a bundled plugin offers no approval to repeat"
        );
        assert!(
            says(window, "trust", GROUPING_ID).is_none(),
            "the trust decision belongs to manually installed code"
        );
        assert!(support::plugin_is_on(window, GROUPING_ID));
        support::close_settings(window, cx);
        render(window, cx);
        support::approve_plugin(window, cx, VIEWER_ID);
        render(window, cx);
        window.click(
            format!("proofread-commit-row/{}", record_comparison_id()),
            cx,
        );
        render(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    select_viewer_tool(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(visible_summary(window).is_some(), "the viewer computes");
        assert!(window.find("proofread-group-row/record").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_manual_copy_of_a_bundled_plugin_neither_replaces_it_nor_borrows_its_trust(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::with_bundled(&["grouping-plugin"], &["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    open_page(cx, handle, GROUPING_ID);

    cx.update_window(handle, |_, window, cx| {
        assert!(
            support::plugin_page_says(window, "identity", GROUPING_ID)
                .is_some_and(|words| words.starts_with("Bundled with Proofread")),
            "the bundled copy is the one listed"
        );
        support::close_settings(window, cx);
        support::run_command(window, cx, "Plugins…");
        render(window, cx);
        assert!(
            window
                .find("proofread-plugin-folder-problem/0")
                .label()
                .is_some_and(|label| label.contains(GROUPING_ID)),
            "the shadowed manual copy is reported, not silently dropped"
        );
    })
    .unwrap();
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(host.entries().len(), 1);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(GROUPING_ID));
    });
}

#[gpui_kit::test]
fn a_plugin_that_wants_a_family_another_already_provides_fails_alone(cx: &mut TestAppContext) {
    // The comparison fixture also declares a grouping provider, which the
    // grouping package already owns: its load is refused, and the package that
    // was working keeps working.
    let fixtures = Fixtures::new(&["comparison-plugin", "grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    open_record_with(
        cx,
        handle,
        &[GROUPING_ID, "dev.proofread.fixture.comparison"],
    );

    cx.update_window(handle, |_, window, _| {
        let alert = window
            .find("proofread-plugin-error")
            .label()
            .expect("the refusal is shown")
            .to_string();
        assert!(
            alert.contains("Couldn't load Fixture comparison")
                && alert.contains("already provided by `dev.proofread.fixture.grouping`"),
            "the refusal names both plugins: {alert}"
        );
        assert!(
            window
                .find(format!("proofread-plugin-view/{GROUPING_ID}"))
                .visible(),
            "the plugin that was already loaded stays"
        );
        assert!(window.find("proofread-group-row/record").visible());
        assert!(
            window
                .try_find("proofread-comparison-tool/artifact-diff")
                .is_none(),
            "nothing the refused plugin declared stays active"
        );
    })
    .unwrap();
}
