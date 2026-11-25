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
        let (Some(original), Some(modified)) =
            (file.original().version(), file.modified().version())
        else {
            continue;
        };
        let (Some(original), Some(modified)) =
            (original.content().as_text(), modified.content().as_text())
        else {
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
        assert!(result.summary().contains("revision 1"));
        assert!(!result.rows().is_empty());
        assert!(result.original_digest() != result.modified_digest());
        assert!(host.comparison_error().is_none());
    });
}

/// Open the sample, approve the fixture, and select its tool on the second
/// commit, leaving the prepared request and the first computed result in place.
fn plugin_result_on_second_commit(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        let second = proofread_sample::SampleReview::new().commits()[1]
            .comparison()
            .id()
            .clone();
        window.click(format!("proofread-commit-row/{second}"), cx);
        window.render_frame(cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn changing_the_comparison_recomputes_the_plugin_result_and_never_shows_the_old_one(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    let first = cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        host.comparison_result().expect("the first result")
    });

    // Select the third sample commit: a different explicit comparison.
    let third = proofread_sample::SampleReview::new().commits()[2]
        .comparison()
        .clone();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-commit-row/{}", third.id()), cx);
        // The comparison changed synchronously; the result that belonged to the
        // previous comparison must not remain displayed while the new request
        // is prepared.
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the previous comparison's result is not displayed under the new comparison"
        );
        assert!(
            window.find("proofread-plugin-comparison-pending").visible(),
            "the plugin region reports that the new comparison is being prepared"
        );
    })
    .unwrap();

    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let second = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .expect("the new comparison's result is displayed")
            .to_string();
        assert_ne!(
            second,
            format!(
                "original {} · modified {}",
                first.original_digest(),
                first.modified_digest()
            ),
            "the plugin computed on the new comparison's contents"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the new result");
        assert!(
            result.request() > first.request(),
            "the result answers the new comparison generation"
        );
        let (path, original, modified) = first_artifact(&third);
        assert_eq!(result.path(), path);
        assert_eq!(result.original_digest(), fnv1a_hex(original));
        assert_eq!(result.modified_digest(), fnv1a_hex(modified));
        assert!(result.plugin() == FIXTURE_ID);
    });
}

/// Unload the fixture, rewrite its separately supplied entry, approve it again
/// with the same host, and select its tool.
fn reload_fixture(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    fixtures: &Fixtures,
    change: impl FnOnce(&str) -> String,
) {
    window.click("proofread-plugin-unload", cx);
    window.render_frame(cx);
    let path = fixtures.base.join("plugins/comparison-plugin/main.js");
    let source = fs::read_to_string(&path).expect("read the fixture entry");
    fs::write(&path, change(&source)).expect("rewrite the fixture entry");
    approve_fixture(window, cx);
    window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
    window.render_frame(cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn the_same_input_recomputes_when_the_separately_supplied_plugin_logic_changes(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    let before = cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        host.comparison_result().expect("the first result")
    });

    cx.update_window(handle, |_, window, cx| {
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "const REVISION = \"revision 1\";",
                "const REVISION = \"revision 9\";",
            )
        });

        let summary = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .expect("the recomputed summary")
            .to_string();
        assert!(
            summary.contains("revision 9"),
            "the changed plugin logic produced the summary: {summary}"
        );
        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .expect("the recomputed digests")
            .to_string();
        assert_eq!(
            digests,
            format!(
                "original {} · modified {}",
                before.original_digest(),
                before.modified_digest()
            ),
            "the supplied contents did not change, only the plugin's computation"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let after = host.comparison_result().expect("the recomputed result");
        assert!(after.summary() != before.summary());
        assert_eq!(after.original_digest(), before.original_digest());
        assert_eq!(after.modified_digest(), before.modified_digest());
    });
}

#[gpui_kit::test]
fn an_invalid_result_is_refused_and_the_built_in_route_remains_usable(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace("request: generation,", "request: generation + 7,")
        });

        let error = window.find("proofread-plugin-comparison-error");
        assert_eq!(error.role(), Some(Role::Alert));
        assert!(error.visible());
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("answers generation") && message.contains("is current"),
            "the boundary names the stale result: {message}"
        );
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "an invalid result is not displayed as a comparison"
        );

        // The built-in comparison remains the workspace's usable route.
        assert!(window.find("proofread-comparison-tool-text").visible());
        assert!(window.find("proofread-file-indicator").visible());
        window.click("proofread-comparison-tool-text", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "returning to the built-in tool clears the plugin failure"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true)
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_result().is_none());
        assert!(host.comparison_error().is_none());
        assert_eq!(host.comparison_selection(), ComparisonToolSelection::Text);
    });
}

#[gpui_kit::test]
fn a_failing_plugin_computation_is_surfaced_without_taking_the_host_down(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "  const before = original.split(\"\\n\");",
                "  throw new Error(\"fixture computation refused\");",
            )
        });

        let error = window.find("proofread-plugin-comparison-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("fixture computation refused"),
            "the plugin's own failure reaches the region: {message}"
        );
        assert!(window.find("proofread-history-pane").visible());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_error().is_some());
        assert!(
            host.loaded().is_some(),
            "a failed computation is not an unload"
        );
    });
}

#[gpui_kit::test]
fn an_oversized_result_is_refused_at_the_boundary(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "  return {\n    schema:",
                "  rows.push(...Array.from({ length: 200 }, (_, i) => ({ text: `filler ${i}`, changed: false })));\n  return {\n    schema:",
            )
        });

        let error = window.find("proofread-plugin-comparison-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("at most 128 are accepted"),
            "the result bound is enforced: {message}"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_error().is_some());
        assert!(host.comparison_result().is_none());
    });
}

#[gpui_kit::test]
fn unloading_removes_the_contribution_and_its_result_while_the_comparison_stays(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert!(window.find("proofread-plugin-comparison").visible());
        window.click("proofread-plugin-unload", cx);
        window.render_frame(cx);
        window.render_frame(cx);

        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "an unloaded plugin's contribution is no longer offered"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true),
            "the built-in tool is selected again"
        );
        assert!(window.try_find("proofread-plugin-comparison").is_none());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(window.find("proofread-commit-subject").visible());

        // Loading the unchanged fixture again offers and computes it again with
        // the same host: nothing from the previous load survives.
        approve_fixture(window, cx);
        assert!(
            window
                .find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .visible()
        );
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.find("proofread-plugin-comparison").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.loaded().is_some());
        assert!(host.comparison_result().is_some());
    });
}

#[gpui_kit::test]
fn only_the_newest_prepared_comparison_becomes_the_request(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    let sample = proofread_sample::SampleReview::new();
    let second = sample.commits()[1].comparison().id().clone();
    let third = sample.commits()[2].comparison().clone();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        // Two comparisons are selected before either preparation can run: the
        // first preparation finishes late and must not become the request.
        window.click(format!("proofread-commit-row/{second}"), cx);
        window.click(format!("proofread-commit-row/{}", third.id()), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host
            .comparison_result()
            .expect("the newest comparison's result");
        assert_eq!(result.path(), first_artifact(&third).0);
        let digests = format!(
            "original {} · modified {}",
            fnv1a_hex(first_artifact(&third).1),
            fnv1a_hex(first_artifact(&third).2)
        );
        assert_eq!(
            format!(
                "original {} · modified {}",
                result.original_digest(),
                result.modified_digest()
            ),
            digests,
            "the late preparation for the replaced comparison never answered"
        );
    });
}

#[gpui_kit::test]
fn a_comparison_without_a_supported_artifact_is_reported_not_invented(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The first sample comparison is an added-only baseline: it has no
        // original side, so this contract cannot carry it.
        open_sample(window, cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let error = window.find("proofread-plugin-comparison-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("no artifact the selected tool can compare"),
            "the unsupported comparison is named: {message}"
        );
        assert!(window.find("proofread-file-indicator").visible());

        // Selecting a comparison with both sides recovers the plugin tool.
        let third = proofread_sample::SampleReview::new().commits()[2]
            .comparison()
            .id()
            .clone();
        window.click(format!("proofread-commit-row/{third}"), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.find("proofread-plugin-comparison").visible());
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none()
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_result().is_some());
        assert!(host.comparison_error().is_none());
    });
}

#[gpui_kit::test]
fn a_malformed_contribution_fails_the_load_and_a_fixed_fixture_recovers(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let path = fixtures.base.join("plugins/comparison-plugin/main.js");
    let source = fs::read_to_string(&path).expect("read the fixture entry");
    fs::write(
        &path,
        source.replace(
            "register_comparison_tool(\"artifact-diff\",",
            "register_comparison_tool(\"Bad Id\",",
        ),
    )
    .expect("rewrite the fixture entry");

    let (handle, view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        window.click("proofread-plugins", cx);
        window.render_frame(cx);
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert_eq!(
            window.find(format!("plugin-status-{FIXTURE_ID}")).label(),
            Some("Couldn't load")
        );
        window.click("plugins-close", cx);
        window.render_frame(cx);

        let error = window.find("proofread-plugin-error");
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("comparison tool id"),
            "the refused contribution is named: {message}"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none()
        );

        // Fix the separately supplied fixture and load it again in the same
        // host: the previous failure leaves nothing behind.
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(
            &path,
            source.replace(
                "register_comparison_tool(\"Bad Id\",",
                "register_comparison_tool(\"artifact-diff\",",
            ),
        )
        .expect("rewrite the fixture entry");
        window.click("proofread-plugin-error-dismiss", cx);
        window.render_frame(cx);
        approve_fixture(window, cx);
        assert!(
            window
                .find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .visible()
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert!(host.comparison_tools().len() == 1);
    });
}

#[gpui_kit::test]
fn the_tool_routes_stay_usable_at_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    plugin_result_on_second_commit(cx, handle);

    assert_minimum_tool_surfaces(cx, handle);

    let zoomed = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(zoomed.width, gpui_kit::px(800.));
    assert_eq!(zoomed.height, gpui_kit::px(600.));
    assert_minimum_tool_surfaces(cx, handle);
}

fn assert_minimum_tool_surfaces(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let header = window.find("proofread-detail-header");
        let selector = window.find("proofread-comparison-tool-selector");
        let text = window.find("proofread-comparison-tool-text");
        let tool = window.find(format!("proofread-comparison-tool/{CONTRIBUTION}"));
        assert!(selector.visible(), "the tool choice stays visible");
        assert!(text.visible(), "the built-in route stays visible");
        assert!(tool.visible(), "the plugin route stays visible");
        assert!(
            selector.bounds().left() >= header.bounds().left()
                && selector.bounds().right() <= header.bounds().right() + gpui_kit::px(1.),
            "the tool choice stays inside its heading band"
        );
        assert!(window.find("proofread-plugin-comparison").visible());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .expect("render the minimum-size Proofread window");
}
