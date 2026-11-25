//! UI integration tests: select the fixture plugin's comparison tool through
//! the production surface and observe the result its own logic computes.
//!
//! The plugin is separately supplied from the repository's fixture directory
//! into a temporary plugin directory; nothing is embedded in the host. The
//! production window, plugin sheet, tool selector, sample review, and native
//! comparison surface are the ones the application ships.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ComparisonToolSelection;
use proofread_extensions::ExtensionSources;

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";
const CONTRIBUTION: &str = "artifact-diff";

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with copies of the repository's fixture files.
struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new(names: &[&str]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-comparison-{}-{}",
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

/// Open the production window on a temporary plugin directory.
fn open(
    cx: &mut TestAppContext,
    fixtures: &Fixtures,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    cx.update(|cx| proofread::open_with(fixtures.sources(), cx))
        .expect("open the production Proofread window")
}

/// Open the sample review through its production command.
fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-open-sample", cx);
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Approve the fixture through the production plugin sheet and dismiss it.
fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-plugins", cx);
    window.render_frame(cx);
    window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
    window.render_frame(cx);
    window.click("plugins-close", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn approving_the_fixture_offers_its_comparison_tool_beside_the_built_in_text_tool(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);

        let text = window.find("proofread-comparison-tool-text");
        assert!(text.visible());
        assert_eq!(text.label(), Some("Text"));
        assert_eq!(
            text.checked(),
            Some(true),
            "the built-in text presentation is the default (segmented buttons expose their selected state as pressed)"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "nothing is offered before the plugin is approved"
        );

        approve_fixture(window, cx);

        let tool = window.find(format!("proofread-comparison-tool/{CONTRIBUTION}"));
        assert!(tool.visible());
        assert_eq!(tool.label(), Some("Fixture artifact comparison"));
        assert_eq!(
            tool.checked(),
            Some(false),
            "the plugin tool is offered, not selected automatically"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true)
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let tools = host.comparison_tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].id(), CONTRIBUTION);
        assert_eq!(tools[0].title(), "Fixture artifact comparison");
        assert_eq!(host.comparison_selection(), ComparisonToolSelection::Text);
        assert!(host.comparison_result().is_none());
    });
}

/// FNV-1a over UTF-16 code units, the digest the fixture documents, computed
/// here independently of the bridge so the assertion does not reuse host code.
fn fnv1a_hex(text: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// The first artifact of the sample's first comparison this contract carries.
fn first_artifact(comparison: &proofread_review::Comparison) -> (&str, &str, &str) {
    for file in comparison.files() {
        let (Some(original), Some(modified)) = (file.original().version(), file.modified().version())
        else {
            continue;
        };
        let (Some(original), Some(modified)) = (
            original.content().as_text(),
            modified.content().as_text(),
        ) else {
            continue;
        };
        return (file.path(), original, modified);
    }
    panic!("the sample's first comparison has a text artifact");
}

#[gpui_kit::test]
fn selecting_the_plugin_tool_displays_the_result_its_logic_computed(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        // The first sample comparison is an added-only baseline; select the
        // second commit, whose comparison has both sides of a changed file.
        let second = proofread_sample::SampleReview::new().commits()[1]
            .comparison()
            .id()
            .clone();
        window.click(format!("proofread-commit-row/{second}"), cx);
        window.render_frame(cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    // The comparison is prepared on a background task; the request is only
    // delivered after it completes.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let result = window.find("proofread-plugin-comparison");
        assert_eq!(result.role(), Some(Role::Region));
        assert!(result.visible(), "the plugin's comparison result is drawn");

        let sample = proofread_sample::SampleReview::new();
        let comparison = sample.commits()[1].comparison();
        let (path, original, modified) = first_artifact(comparison);

        let summary = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .expect("the plugin's summary is shown")
            .to_string();
        assert!(
            summary.contains("revision 1") && summary.contains(path),
            "the summary is the plugin's own: {summary}"
        );
        assert!(
            summary.contains("changed lines"),
            "the plugin computed a comparison summary: {summary}"
        );

        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .expect("the plugin's digests are shown")
            .to_string();
        assert_eq!(
            digests,
            format!(
                "original {} · modified {}",
                fnv1a_hex(original),
                fnv1a_hex(modified)
            ),
            "the plugin's result is computed from the exact supplied contents"
        );

        let tool_title = window
            .find("proofread-plugin-comparison-tool")
            .label()
            .expect("the result names its tool")
            .to_string();
        assert_eq!(tool_title, "Fixture artifact comparison");
        assert!(
            window.find("proofread-comparison-tool-text").visible(),
            "the built-in comparison route stays available"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(
            host.comparison_selection(),
            ComparisonToolSelection::Plugin {
                contribution: CONTRIBUTION.to_owned()
            }
        );
        let result = host.comparison_result().expect("a validated result");
        assert_eq!(result.plugin(), FIXTURE_ID);
        assert_eq!(result.contribution(), CONTRIBUTION);
        assert_eq!(result.summary().contains("revision 1"), true);
        assert!(!result.rows().is_empty());
        assert!(result.original_digest() != result.modified_digest());
        assert!(host.comparison_error().is_none());
    });
}
