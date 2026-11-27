//! UI integration tests: two independently installed trusted plugins in one
//! review.
//!
//! A viewer package (a comparison tool only) and a grouping package (review
//! groups only) are supplied from the repository's fixture directory into one
//! plugin directory and operated through the production plugin sheet, tool
//! selector and review outline. These tests cover the trusted plugin contract:
//! packages compose and unload independently. They are not adversarial
//! isolation tests.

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

/// A temporary plugin directory with copies of the repository's fixtures.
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

    fn sources(&self) -> ExtensionSources {
        ExtensionSources::at(self.base.join("plugins"), self.base.join("data"))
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
    cx.update(|cx| proofread::open_with(fixtures.sources(), cx))
        .expect("open the production Proofread window")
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

/// Open the sample on the record commit and approve the named plugins through
/// the production plugin sheet.
fn open_record_with(cx: &mut TestAppContext, handle: AnyWindowHandle, approve: &[&str]) {
    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        window.click("proofread-open-sample", cx);
        render(window, cx);
        window.click(
            format!("proofread-commit-row/{}", record_comparison_id()),
            cx,
        );
        render(window, cx);
        window.click("proofread-plugins", cx);
        window.render_frame(cx);
        for id in approve {
            approve_in_sheet(window, id, cx);
        }
        window.click("plugins-close", cx);
        render(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Approve one plugin in the open sheet, scrolling the list the way a reviewer
/// does when the row is below the fold.
fn approve_in_sheet(window: &mut gpui_kit::Window, id: &str, cx: &mut gpui_kit::App) {
    let button = format!("plugin-approve-{id}");
    for _ in 0..8 {
        // The sheet's footer sits below the scrolling list: a button under it
        // is on screen but not reachable.
        let footer = window.find("plugins-close").bounds().top();
        if window
            .try_find(button.clone())
            .is_some_and(|b| b.visible() && b.bounds().bottom() + gpui_kit::px(24.) < footer)
        {
            break;
        }
        window.scroll(
            format!("plugin-name-{id}"),
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-200.))),
            cx,
        );
        window.render_frame(cx);
    }
    window.click(button, cx);
    window.render_frame(cx);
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

fn unload(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-plugin-unload/{id}"), cx);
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
    unload(cx, handle, VIEWER_ID);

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
            window.find("proofread-comparison-tool-text").visible(),
            "the built-in comparison remains"
        );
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
    unload(cx, handle, GROUPING_ID);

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
