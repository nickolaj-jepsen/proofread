//! UI integration tests: select the fixture plugin's comparison tool through
//! the production surface and observe the result its own logic computes over a
//! genuinely structured artifact.
//!
//! The plugin is separately supplied from the repository's fixture directory
//! into a temporary plugin directory; nothing is embedded in the host. The
//! production window, plugin sheet, tool selector, sample review, artifact
//! file navigation, and native comparison surface are the ones the application
//! ships.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ComparisonToolSelection;
use proofread_extensions::ExtensionSources;
use proofread_review::Comparison;
use proofread_sample::{REVIEW_RECORD_PATH, SampleCommit, SampleReview};

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";
const CONTRIBUTION: &str = "artifact-diff";

const RECORD_MEDIA: &str = proofread_sample::REVIEW_RECORD_MEDIA;
const RECORD_SCHEMA: &str = proofread_sample::REVIEW_RECORD_SCHEMA;

/// The sample commit whose comparison contains a text file first and the
/// structured record second.
const MIXED_COMMIT: usize = 5;
/// The sample commit whose comparison carries only the structured record.
const RECORD_COMMIT: usize = 6;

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

    fn entry(&self) -> PathBuf {
        self.base.join("plugins/comparison-plugin/main.js")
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

fn sample() -> SampleReview {
    SampleReview::new()
}

fn sample_commit(index: usize) -> SampleCommit {
    sample().commits()[index].clone()
}

/// Both sides' bytes of the sample's structured record in one comparison.
fn record_bytes(comparison: &Comparison) -> (Vec<u8>, Vec<u8>) {
    let file = comparison
        .files()
        .iter()
        .find(|file| file.path() == REVIEW_RECORD_PATH)
        .expect("the sample comparison carries the record");
    let side = |side: &proofread_review::FileSide| {
        side.version()
            .expect("both record sides exist")
            .content()
            .bytes()
            .to_vec()
    };
    (side(file.original()), side(file.modified()))
}

/// FNV-1a over bytes, the digest the fixture documents, computed here
/// independently of the bridge so the assertion does not reuse host code.
fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Open the sample review through its production command.
fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-open-sample", cx);
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Select one sample commit through its production history row, and move to
/// the structured record when the comparison has a text file before it.
fn open_commit(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    index: usize,
    to_record: bool,
) {
    let id = sample().commits()[index].comparison().id().clone();
    window.click(format!("proofread-commit-row/{id}"), cx);
    window.render_frame(cx);
    window.render_frame(cx);
    if to_record {
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
        window.render_frame(cx);
    }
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

/// Open the sample on a comparison, approve the fixture, select its tool, and
/// leave the computed result on screen.
fn plugin_result_on(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    index: usize,
    to_record: bool,
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, index, to_record);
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
    let path = fixtures.entry();
    let source = fs::read_to_string(&path).expect("read the fixture entry");
    fs::write(&path, change(&source)).expect("rewrite the fixture entry");
    approve_fixture(window, cx);
    window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
    window.render_frame(cx);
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
        open_commit(window, cx, RECORD_COMMIT, false);

        let text = window.find("proofread-comparison-tool-text");
        assert!(text.visible());
        assert_eq!(text.label(), Some("Text"));
        assert_eq!(
            text.checked(),
            Some(true),
            "the built-in text presentation is the default"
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
        assert_eq!(tools[0].media_type(), RECORD_MEDIA);
        assert_eq!(host.comparison_selection(), ComparisonToolSelection::Text);
        assert!(host.comparison_result().is_none());
    });
}

#[gpui_kit::test]
fn selecting_the_plugin_tool_parses_the_selected_artifact_and_displays_its_computation(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

    let comparison = sample_commit(RECORD_COMMIT).comparison().clone();
    let (original, modified) = record_bytes(&comparison);

    cx.update_window(handle, |_, window, _| {
        let result = window.find("proofread-plugin-comparison");
        assert_eq!(result.role(), Some(Role::Region));
        assert!(result.visible(), "the plugin's comparison result is drawn");

        let summary = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .expect("the plugin's summary is shown")
            .to_string();
        assert!(
            summary.contains("revision 1") && summary.contains(REVIEW_RECORD_PATH),
            "the summary is the plugin's own: {summary}"
        );
        assert!(
            summary.contains("changed fields"),
            "the plugin parsed fields from the structured artifact: {summary}"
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
                fnv1a_hex(&original),
                fnv1a_hex(&modified)
            ),
            "the plugin's result is computed from the exact supplied bytes"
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

        // A field the fixture's parser found: status moved review → approved.
        assert!(
            window
                .find_all_by_label("status: review → approved")
                .iter()
                .any(|row| row.visible()),
            "the plugin compared the record's fields, not a text patch"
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
        assert_eq!(result.path(), REVIEW_RECORD_PATH);
        assert!(!result.rows().is_empty());
        assert_eq!(result.original_digest(), fnv1a_hex(&original));
        assert_eq!(result.modified_digest(), fnv1a_hex(&modified));
        assert!(host.comparison_error().is_none());
    });
}

#[gpui_kit::test]
fn the_built_in_route_names_an_unsupported_artifact_instead_of_showing_no_changes(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, MIXED_COMMIT, false);

        // The comparison's text file is still a real text diff…
        assert!(window.find("proofread-file-indicator").visible());
        // …and the structured artifact is named accurately.
        let band = window.find("proofread-unsupported-artifacts");
        assert_eq!(band.role(), Some(Role::Group));
        let summary = window
            .find(format!(
                "proofread-unsupported-artifact/{REVIEW_RECORD_PATH}"
            ))
            .label()
            .expect("the artifact is named")
            .to_string();
        for expected in [
            REVIEW_RECORD_PATH,
            RECORD_MEDIA,
            RECORD_SCHEMA,
            "bytes",
            "built-in text comparison does not present",
        ] {
            assert!(
                summary.contains(expected),
                "the unsupported summary names `{expected}`: {summary}"
            );
        }

        // Change navigation into the artifact file says so in the caption too.
        window.click("proofread-next-change", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 2")
        );
        assert_eq!(
            window.find("proofread-change-indicator").label(),
            Some("Not shown as text")
        );

        // An artifact-only comparison is not an empty or unchanged diff.
        open_commit(window, cx, RECORD_COMMIT, false);
        assert!(
            window
                .find(format!(
                    "proofread-unsupported-artifact/{REVIEW_RECORD_PATH}"
                ))
                .visible()
        );
        assert_eq!(
            window.find("proofread-change-indicator").label(),
            Some("Not shown as text")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_selected_file_is_the_one_compared_and_a_mismatch_is_named(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, MIXED_COMMIT, false);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        // The first file of this comparison is text. Selecting the artifact
        // tool must refuse it explicitly and must not quietly compare another
        // file from the same comparison.
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let error = window.find("proofread-plugin-comparison-error");
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("docs/sample-review.md") && message.contains("text/plain"),
            "the selected file and its media are named: {message}"
        );
        assert!(window.try_find("proofread-plugin-comparison").is_none());

        // Selecting the structured artifact is an explicit user action, and it
        // changes both the built-in presentation and the plugin request.
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none()
        );
        assert!(window.find("proofread-plugin-comparison").visible());
        let result = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            result.contains(REVIEW_RECORD_PATH),
            "the result names the explicitly selected artifact: {result}"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the artifact's result");
        assert_eq!(result.path(), REVIEW_RECORD_PATH);
        assert!(host.comparison_error().is_none());
    });
}

#[gpui_kit::test]
fn changing_the_selected_artifact_recomputes_and_never_shows_the_old_result(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

    let first = cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        host.comparison_result().expect("the first result")
    });

    // Select the mixed commit and immediately choose the artifact file.
    cx.update_window(handle, |_, window, cx| {
        let mixed = sample_commit(MIXED_COMMIT).comparison().id().clone();
        window.click(format!("proofread-commit-row/{mixed}"), cx);
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the previous artifact's result is not displayed under the new selection"
        );
        assert!(window.find("proofread-plugin-comparison-pending").visible());
    })
    .unwrap();

    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .expect("the new selection's result is displayed")
            .to_string();
        assert_ne!(
            digests,
            format!(
                "original {} · modified {}",
                first.original_digest(),
                first.modified_digest()
            ),
            "the plugin computed on the newly selected artifact's bytes"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the new result");
        assert!(result.request() > first.request());
        let (original, modified) = record_bytes(sample_commit(MIXED_COMMIT).comparison());
        assert_eq!(result.path(), REVIEW_RECORD_PATH);
        assert_eq!(result.original_digest(), fnv1a_hex(&original));
        assert_eq!(result.modified_digest(), fnv1a_hex(&modified));
        assert!(result.original_digest() != result.modified_digest());
    });
}

#[gpui_kit::test]
fn selecting_the_tool_while_the_next_artifact_prepares_is_loading_not_unsupported(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, MIXED_COMMIT, true);

    let next = sample_commit(RECORD_COMMIT).comparison().id().clone();
    cx.update_window(handle, |_, window, cx| {
        // Select the next comparison and immediately choose the already
        // selected tool, before its bytes can be prepared.
        window.click(format!("proofread-commit-row/{next}"), cx);
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);

        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "a comparison whose preparation is still pending is not unsupported"
        );
        assert!(
            window.find("proofread-plugin-comparison-pending").visible(),
            "the plugin region reports that the comparison is being prepared"
        );
    })
    .unwrap();

    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "the valid prepared request clears any earlier failure"
        );
        assert!(window.find("proofread-plugin-comparison").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_error().is_none());
        assert!(host.comparison_result().is_some());
    });
}

#[gpui_kit::test]
fn only_the_newest_prepared_artifact_becomes_the_request(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    let mixed = sample_commit(MIXED_COMMIT).comparison().id().clone();
    let record = sample_commit(RECORD_COMMIT).comparison().clone();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        // Two comparisons are selected before either preparation can run: the
        // first preparation finishes late and must not become the request.
        window.click(format!("proofread-commit-row/{mixed}"), cx);
        window.click(format!("proofread-commit-row/{}", record.id()), cx);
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
            .expect("the newest artifact's result");
        assert_eq!(result.path(), REVIEW_RECORD_PATH);
        let (original, modified) = record_bytes(&record);
        assert_eq!(result.original_digest(), fnv1a_hex(&original));
        assert_eq!(result.modified_digest(), fnv1a_hex(&modified));
    });
}

#[gpui_kit::test]
fn the_same_bytes_recompute_when_the_separately_supplied_plugin_logic_changes(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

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
            "the supplied bytes did not change, only the plugin's computation"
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
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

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
fn a_failing_artifact_parser_is_surfaced_without_taking_the_host_down(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

    cx.update_window(handle, |_, window, cx| {
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "  const before = content(",
                "  throw new Error(\"fixture artifact parser refused\");\n  const before = content(",
            )
        });

        let error = window.find("proofread-plugin-comparison-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("fixture artifact parser refused"),
            "the plugin's own failure reaches the region: {message}"
        );
        assert!(window.find("proofread-history-pane").visible());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_error().is_some());
        assert!(host.loaded().is_some(), "a failed parse is not an unload");
    });
}

#[gpui_kit::test]
fn an_oversized_result_is_refused_at_the_boundary(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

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
fn unloading_removes_the_contribution_and_its_result_while_the_artifact_stays(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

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
        assert!(
            window.find("proofread-unsupported-artifacts").visible(),
            "the built-in route still names the structured artifact"
        );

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
fn a_malformed_contribution_fails_the_load_and_a_fixed_fixture_recovers(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let path = fixtures.entry();
    let source = fs::read_to_string(&path).expect("read the fixture entry");
    fs::write(
        &path,
        source.replace(
            "const MEDIA = \"application/vnd.proofread.review-record\";",
            "const MEDIA = \"bad media\";",
        ),
    )
    .expect("rewrite the fixture entry");

    let (handle, view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT, false);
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
            message.contains("artifact media type"),
            "the refused contribution is named: {message}"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none()
        );

        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(
            &path,
            source.replace(
                "const MEDIA = \"bad media\";",
                "const MEDIA = \"application/vnd.proofread.review-record\";",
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
        assert_eq!(host.comparison_tools().len(), 1);
    });
}

#[gpui_kit::test]
fn the_tool_routes_stay_usable_at_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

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
        assert!(
            window.find("proofread-unsupported-artifacts").visible()
                || window.find("proofread-file-indicator").visible()
        );
    })
    .expect("render the minimum-size Proofread window");
}

#[gpui_kit::test]
fn replacing_the_comparison_invalidates_previous_plugin_work(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    plugin_result_on(cx, handle, RECORD_COMMIT, false);

    let extensions = cx.update(|cx| view.read(cx).extensions().clone());
    let empty = Comparison::new(
        proofread_review::ComparisonId::new("test/empty"),
        proofread_review::Snapshot::new(proofread_review::SnapshotId::new("test/empty/a"), "A"),
        proofread_review::Snapshot::new(proofread_review::SnapshotId::new("test/empty/b"), "B"),
        [],
    );

    // This is the production host's public owner operation with no selected
    // artifact: the same boundary the detail calls before its own fallible
    // presentation work (and for a comparison with no files).
    cx.update(|cx| {
        extensions.update(cx, |host, cx| {
            host.observe_comparison(&empty, None, cx);
        });
    });

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(
            host.comparison_result().is_none(),
            "the replaced comparison's plugin result is not retained"
        );
        assert!(host.comparison_error().is_none());
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the replaced comparison's native result is no longer displayed"
        );
        assert!(
            window
                .find("proofread-plugin-comparison-unavailable")
                .visible(),
            "with no artifact selected nothing is loading, and the region says so"
        );
        assert!(
            window
                .try_find("proofread-plugin-comparison-pending")
                .is_none(),
            "the region must not claim a preparation that does not exist"
        );
    })
    .unwrap();
}
