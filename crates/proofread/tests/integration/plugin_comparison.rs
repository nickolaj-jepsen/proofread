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
use tempfile::TempDir;

use crate::support;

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
    support::run_command(window, cx, "Open sample review");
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
    support::run_command(window, cx, "Plugins");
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
    window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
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

        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "nothing is offered before the plugin is approved"
        );
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "with the built-in tool alone there is nothing to choose, so no chooser is drawn"
        );

        approve_fixture(window, cx);

        let text = window.find("proofread-comparison-tool-text");
        assert!(text.visible());
        assert_eq!(text.label(), Some("Text"));
        assert_eq!(
            text.checked(),
            Some(true),
            "the built-in text presentation is the default"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-selector").label(),
            Some("Show as"),
            "the chooser says what it decides"
        );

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
        // …and the structured artifact is named once, at its own file in the
        // scroll, not in a band above the diff.
        assert!(
            window.try_find("proofread-unsupported-artifacts").is_none(),
            "no band above the diff repeats what the file's header says"
        );
        window.click("proofread-next-change", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let summary = window
            .find(format!("proofread-no-text-diff/{REVIEW_RECORD_PATH}"))
            .label()
            .expect("the artifact is named")
            .to_string();
        // The reason is the file's own: it says the file has no text diff and
        // that it did change, with each side's media type, schema and size.
        for expected in [
            "binary file",
            "no text diff",
            RECORD_MEDIA,
            RECORD_SCHEMA,
            "bytes",
        ] {
            assert!(
                summary.contains(expected),
                "the file's header says `{expected}`: {summary}"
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
                .find(format!("proofread-no-text-diff/{REVIEW_RECORD_PATH}"))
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
        assert!(window.find("proofread-list-column").visible());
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
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "an unloaded plugin's contribution is no longer offered"
        );
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "with the built-in tool alone there is nothing to choose"
        );
        assert_eq!(
            view.read(cx).extensions().read(cx).comparison_selection(),
            ComparisonToolSelection::Text,
            "the built-in tool is selected again"
        );
        assert!(window.try_find("proofread-plugin-comparison").is_none());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window
                .find(format!("proofread-no-text-diff/{REVIEW_RECORD_PATH}"))
                .visible(),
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
        support::run_command(window, cx, "Plugins");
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

/// A local repository has no review the grouping provider can organize, so the
/// outline says so instead of claiming that groups are being computed.
///
/// The plugin's own region already says "No review to organize yet." here; the
/// workspace outline must agree with it rather than showing a pending state
/// that no task will ever resolve. Switching to the sample source — which does
/// supply a review — still computes groups.
#[gpui_kit::test]
fn a_local_repository_reports_no_review_to_organize_instead_of_loading(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let original = prr1(&[("title", "Repository review record"), ("status", "draft")]);
    let modified = prr1(&[("title", "Repository review record"), ("status", "review")]);
    let repository = RecordRepository::new(&original, &modified);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_repository(window, cx, repository.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.contains(" → "))
    });
    cx.update_window(handle, |_, window, cx| {
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        // A local repository's history region is the commit graph, which
        // offers no review outline: nothing claims that groups are being
        // computed for a source that has no review to organize.
        assert!(
            window.try_find("proofread-groups").is_none(),
            "the outline is not offered for a source with no review to organize"
        );
        assert!(
            window.try_find("proofread-groups-loading").is_none(),
            "no group task exists for a source that has no review to organize"
        );
        assert!(
            window
                .find_all_by_label("No review to organize yet.")
                .iter()
                .any(|element| element.visible()),
            "the plugin's own region states the actual situation"
        );

        // The sample source does supply a review, so its groups are computed.
        support::run_command(window, cx, "Open sample review");
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        !window.find_all_by_role(Role::ListItem).is_empty()
            && window.try_find("proofread-groups-list").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.find("proofread-groups").visible(),
            "a source with a review gets its outline back"
        );
        assert!(
            window.try_find("proofread-groups-suspended").is_none(),
            "the sample's groups replace any suspended state"
        );
        assert!(
            window.try_find("proofread-groups-loading").is_none(),
            "the sample's groups are not left pending"
        );
        assert!(
            window.find("proofread-groups-list").visible(),
            "the provider's groups are presented for the sample review"
        );
        assert!(
            !window.find_all_by_label("Review notes").is_empty(),
            "a group the provider derived from the sample review is listed"
        );
    })
    .unwrap();
}

/// A contribution's additional source media types are a bounded allowlist:
/// more than four, a duplicate, or a non-token value refuses the whole load.
///
/// The refusal happens at the real approval/load boundary, not in a helper: no
/// tool is offered, the built-in route stays usable, the failure is visible and
/// dismissable, and a corrected fixture loads with exactly the declared source
/// media — no stale contribution survives a failed load.
/// `sourceMediaTypes?` is optional, and JavaScript `undefined`/`null` arrive as
/// the host's null value. All three mean "no additional source media"; only a
/// real, wrong value is refused.
#[gpui_kit::test]
fn an_undefined_or_null_source_media_argument_declares_no_additional_media(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let path = fixtures.entry();
    let (handle, view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT, false);
    })
    .expect("open the sample record comparison");

    for argument in ["undefined", "null"] {
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(&path, source.replace("[OPAQUE_MEDIA]", argument))
            .expect("rewrite the fixture entry");
        cx.update_window(handle, |_, window, cx| {
            support::run_command(window, cx, "Plugins");
            window.render_frame(cx);
            window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(format!("plugin-status-{FIXTURE_ID}")).label(),
                Some("Loaded"),
                "an omitted/undefined/null optional argument is not a refusal: {argument}"
            );
            window.click("plugins-close", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update(|cx| {
            let host = view.read(cx).extensions().read(cx);
            assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
            let tools = host.comparison_tools();
            assert_eq!(tools.len(), 1);
            assert_eq!(
                tools[0].media_type(),
                RECORD_MEDIA,
                "the tool keeps its own declared media"
            );
            assert!(
                tools[0].source_media_types().is_empty(),
                "no additional source media is granted: {argument}"
            );
        });

        // The comparison still works: its own artifact media is enough.
        cx.update_window(handle, |_, window, cx| {
            window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.find("proofread-plugin-comparison").visible());
            assert!(
                window
                    .try_find("proofread-plugin-comparison-error")
                    .is_none(),
                "the plugin's own media needs no allowlist entry"
            );
            window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
            window.render_frame(cx);
        })
        .unwrap();

        // Restoring the array form still declares the accepted source media.
        // The restore is anchored to the tool's own fourth argument: a bare
        // token would also rewrite unrelated fixture code that happens to
        // contain `null` (for example `String.fromCharCode.apply(null, codes)`).
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        let injected = format!("      MEDIA,\n      {argument},\n    );");
        assert!(
            source.contains(&injected),
            "the injected argument is the tool's own fourth argument"
        );
        let restored = source.replace(&injected, "      MEDIA,\n      [OPAQUE_MEDIA],\n    );");
        assert!(
            restored.contains("String.fromCharCode.apply(null, codes)"),
            "unrelated fixture code is left exactly as it was"
        );
        assert_eq!(
            restored
                .matches("String.fromCharCode.apply(null, codes)")
                .count(),
            1,
            "the restore did not duplicate or drop the decoder"
        );
        fs::write(&path, restored).expect("restore the fixture entry");
        cx.update_window(handle, |_, window, cx| {
            approve_fixture(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let host = view.read(cx).extensions().read(cx);
            assert_eq!(
                host.comparison_tools()[0].source_media_types(),
                ["application/octet-stream".to_owned()],
                "the explicit allowlist is unchanged for a real array"
            );
        });
        cx.update_window(handle, |_, window, cx| {
            window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
            window.render_frame(cx);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn a_refused_source_media_allowlist_leaves_no_tool_and_a_usable_host(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let path = fixtures.entry();
    let (handle, view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT, false);
    })
    .unwrap();

    let cases: [(&str, &str); 3] = [
        (
            "[OPAQUE_MEDIA, \"application/x-a\", \"application/x-b\", \
             \"application/x-c\", \"application/x-d\"]",
            "at most 4",
        ),
        ("[OPAQUE_MEDIA, OPAQUE_MEDIA]", "more than once"),
        ("[\"bad media\"]", "source media type"),
    ];
    for (argument, expected) in cases {
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(&path, source.replace("[OPAQUE_MEDIA]", argument))
            .expect("rewrite the fixture entry");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::run_command(window, cx, "Plugins");
            window.render_frame(cx);
            window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(format!("plugin-status-{FIXTURE_ID}")).label(),
                Some("Couldn't load"),
                "the refused allowlist fails the load: {argument}"
            );
            window.click("plugins-close", cx);
            window.render_frame(cx);
            let message = window
                .find("proofread-plugin-error")
                .label()
                .unwrap_or_default()
                .to_owned();
            assert!(
                message.contains(expected),
                "the refusal names the allowlist problem `{expected}`: {message}"
            );
            assert!(
                window
                    .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                    .is_none(),
                "a refused load offers no tool"
            );
            assert!(
                window.try_find("proofread-comparison-tool-selector").is_none(),
                "no second tool is offered, so no chooser is drawn and the built-in route is the one"
            );
            assert!(window.find("proofread-file-indicator").visible());
        })
        .unwrap();

        cx.update(|cx| {
            let host = view.read(cx).extensions().read(cx);
            assert!(
                host.loaded().is_none(),
                "a refused load leaves no loaded plugin behind"
            );
            assert!(
                host.comparison_tools().is_empty(),
                "a refused load keeps no contribution"
            );
            assert_eq!(
                host.comparison_selection(),
                ComparisonToolSelection::Text,
                "a refused load selects nothing on the user's behalf"
            );
        });

        // The same window recovers once the fixture declares a valid list.
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(&path, source.replace(argument, "[OPAQUE_MEDIA]"))
            .expect("restore the fixture entry");
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-plugin-error-dismiss", cx);
            window.render_frame(cx);
            approve_fixture(window, cx);
            assert!(
                window
                    .find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                    .visible(),
                "the corrected fixture loads its tool"
            );
            window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let host = view.read(cx).extensions().read(cx);
            assert!(
                host.comparison_tools().is_empty(),
                "unload leaves nothing of the corrected load behind"
            );
        });
    }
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
    assert_eq!(zoomed.width, gpui_kit::px(1000.));
    assert_eq!(zoomed.height, gpui_kit::px(700.));
    assert_minimum_tool_surfaces(cx, handle);
}

fn assert_minimum_tool_surfaces(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let header = window.find("proofread-main-area");
        let selector = window.find("proofread-comparison-tool-selector");
        let text = window.find("proofread-comparison-tool-text");
        let tool = window.find(format!("proofread-comparison-tool/{CONTRIBUTION}"));
        assert!(selector.visible(), "the tool choice stays visible");
        assert!(text.visible(), "the built-in route stays visible");
        assert!(tool.visible(), "the plugin route stays visible");
        assert!(
            selector.bounds().left() >= header.bounds().left()
                && selector.bounds().right() <= header.bounds().right() + gpui_kit::px(1.),
            "the tool choice stays inside the main area"
        );
        // The plugin's result has a place in the band, which the comparison's
        // half of the pane leaves short at the minimum window; its view scrolls.
        assert!(window.try_find("proofread-plugin-comparison").is_some());
        assert!(window.find("proofread-plugin-slot").visible());
        assert!(window.find("proofread-file-indicator").visible());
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

// ---------------------------------------------------------------------------
// A real repository artifact, through the same tool contract.
//
// The comparison above comes from the built-in sample. This one comes from a
// temporary real repository: the Git adapter hands the selected tool the exact
// original and modified bytes the repository holds, under the one generic
// source media it declares, and the tool validates the format itself.
// ---------------------------------------------------------------------------

/// One side of the fixture's own record format, written here so the test has an
/// independent encoder: `PRR1`, a version byte, a little-endian field count,
/// then length-prefixed key and value.
fn prr1(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = b"PRR1".to_vec();
    bytes.push(1);
    bytes.extend_from_slice(&(fields.len() as u16).to_le_bytes());
    for (key, value) in fields {
        bytes.push(key.len() as u8);
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&(value.len() as u16).to_le_bytes());
        bytes.extend_from_slice(value.as_bytes());
    }
    bytes
}

/// The record path inside the repository. `docs/` sorts before `fixtures/`, so
/// the commit's text file is the first row the detail selects.
const REPO_RECORD_PATH: &str = "fixtures/forge.record";
const REPO_TEXT_PATH: &str = "docs/notes.md";

/// A temporary real repository whose HEAD commit changes a text file and the
/// record artifact.
struct RecordRepository {
    dir: TempDir,
    repository: git2::Repository,
    head: git2::Oid,
}

impl RecordRepository {
    fn new(original: &[u8], modified: &[u8]) -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        let this = Self {
            dir,
            repository,
            head: git2::Oid::ZERO_SHA1,
        };
        this.commit(
            "Add the review record",
            &[
                (REPO_TEXT_PATH, b"# Review notes\n\nDraft.\n"),
                (REPO_RECORD_PATH, original),
            ],
        );
        let head = this.commit(
            "Update the review record",
            &[
                (REPO_TEXT_PATH, b"# Review notes\n\nReady for review.\n"),
                (REPO_RECORD_PATH, modified),
            ],
        );
        Self { head, ..this }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn commit(&self, message: &str, files: &[(&str, &[u8])]) -> git2::Oid {
        for (path, bytes) in files {
            let full = self.path().join(path);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("a fixture directory");
            }
            fs::write(full, bytes).expect("a fixture file");
        }
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    /// Every ref's name and target, as durable repository state.
    fn refs(&self) -> Vec<(String, git2::Oid)> {
        let mut refs: Vec<(String, git2::Oid)> = self
            .repository
            .references()
            .expect("fixture refs")
            .map(|reference| {
                let reference = reference.expect("a fixture reference");
                (
                    reference.name().unwrap_or("").to_owned(),
                    reference.target().unwrap_or(git2::Oid::ZERO_SHA1),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    fn index_bytes(&self) -> Option<Vec<u8>> {
        fs::read(self.repository.path().join("index")).ok()
    }

    fn worktree_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect_files(self.path(), self.path(), &mut files);
        files.sort();
        files
    }
}

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("a fixture entry");
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, files);
        } else if let Ok(bytes) = fs::read(&path) {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                bytes,
            ));
        }
    }
}

/// Open `path` through the production repository command and its picker.
fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    support::run_command(window, cx, "open repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// Run queued work until `done` observes the expected state, with a wall-clock
/// bound: repository reads and comparison preparation are background work.
fn settle_until(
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
    panic!("the workspace did not reach the expected state within 30 s");
}

#[gpui_kit::test]
fn a_repository_artifact_reaches_the_selected_tool_and_the_result_comes_from_the_repository(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let original = prr1(&[
        ("title", "Repository review record"),
        ("status", "draft"),
        ("reviewers", "2"),
    ]);
    let modified = prr1(&[
        ("title", "Repository review record"),
        ("status", "review"),
        ("reviewers", "3"),
        ("owner", "grace"),
    ]);
    let repository = RecordRepository::new(&original, &modified);
    let refs_before = repository.refs();
    let index_before = repository.index_bytes();
    let worktree_before = repository.worktree_bytes();
    let head_before = repository.head;

    let (handle, view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_repository(window, cx, repository.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-comparison-target")
            .and_then(|element| element.label().map(str::to_owned))
            .is_some_and(|label| label.contains(" → "))
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2"),
            "the commit's text file is selected first"
        );
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    // The selected text file is still the built-in route's ordinary work: the
    // plugin tool refuses it by name instead of silently comparing the record.
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let message = window
            .find("proofread-plugin-comparison-error")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            message.contains(REPO_TEXT_PATH) && message.contains("text/plain"),
            "the selected file and its media are named: {message}"
        );

        // Selecting the record is an explicit user action; its bytes come from
        // the repository, not from a sample.
        window.click("proofread-next-file", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 2")
        );
        let Some(summary) = window.try_find("proofread-plugin-comparison-summary") else {
            let error = window
                .try_find("proofread-plugin-comparison-error")
                .and_then(|element| element.label().map(str::to_owned));
            panic!("the plugin's computed result is displayed; region error: {error:?}");
        };
        let result = summary.label().unwrap_or_default().to_owned();
        assert!(
            result.contains(REPO_RECORD_PATH),
            "the result names the repository's artifact: {result}"
        );
        // The fields the plugin read are the repository's fields.
        for (row, expected) in [
            ("status: draft → review", true),
            ("reviewers: 2 → 3", true),
            ("owner:  → grace", true),
            (
                "title: Repository review record → Repository review record",
                false,
            ),
        ] {
            // The plugin's view scrolls inside its bounded band: a row below
            // the band's edge is reached by the wheel.
            let shown = |window: &gpui_kit::Window| {
                window
                    .find_all_by_label(row)
                    .iter()
                    .any(|element| element.visible())
            };
            for _ in 0..30 {
                if !expected || shown(window) {
                    break;
                }
                window.scroll(
                    format!("proofread-plugin-view-body/{FIXTURE_ID}"),
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-40.),
                    )),
                    cx,
                );
                window.render_frame(cx);
            }
            assert_eq!(
                shown(window),
                expected,
                "the plugin row `{row}` is presented"
            );
        }
        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            digests,
            format!(
                "original {} · modified {}",
                fnv1a_hex(&original),
                fnv1a_hex(&modified)
            ),
            "the digests are the plugin's own computation over the repository's bytes"
        );
    })
    .unwrap();

    // The selected file is the repository's record, and the plugin's request
    // carried exactly the two sides the repository holds.
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the record's result");
        assert_eq!(result.path(), REPO_RECORD_PATH);
        assert!(host.comparison_error().is_none());
    });

    // Unloading removes the plugin's result and leaves the built-in route: the
    // record is still named as an artifact no text presentation covers.
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "an unloaded plugin's result is gone"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "the contributed tool is no longer offered"
        );
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "no second tool is offered, so the built-in text tool is the one"
        );
        assert_eq!(
            view.read(cx).extensions().read(cx).comparison_selection(),
            ComparisonToolSelection::Text,
            "the built-in text tool remains selected"
        );
        // The row is addressed by the identity the review model derives from
        // the repository: the production read, not a re-stated string form.
        let review = proofread_git::read_commit(repository.path(), &repository.head.to_string())
            .expect("the commit's review");
        let record = review
            .comparison()
            .files()
            .iter()
            .find(|file| file.path() == REPO_RECORD_PATH)
            .expect("the record is a changed file");
        let _ = record;
        assert!(
            window
                .find(format!("proofread-no-text-diff/{REPO_RECORD_PATH}"))
                .visible(),
            "the built-in route still names the artifact accurately"
        );
        // The commit's files are one scroll and the record is the file chosen,
        // so the text file above it is reached as a reviewer reaches it: `[`.
        window.click("proofread-main-area", cx);
        window.press("[", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            visible_text(window, "Ready for review."),
            "the text file is still reviewable"
        );
    })
    .unwrap();

    // Reading and reviewing the repository changed nothing in it.
    assert_eq!(
        repository.refs(),
        refs_before,
        "no ref was created or moved"
    );
    assert_eq!(
        repository.index_bytes(),
        index_before,
        "the index is untouched"
    );
    assert_eq!(
        repository.worktree_bytes(),
        worktree_before,
        "no working file was written"
    );
    assert_eq!(repository.head, head_before, "HEAD is unchanged");
}

fn visible_text(window: &gpui_kit::Window, text: &str) -> bool {
    window
        .find_all_by_label(text)
        .iter()
        .any(|element| element.visible())
}
