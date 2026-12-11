//! UI integration tests: select a forge source an independently loaded plugin
//! contributes, browse the reviews and comparisons it supplies, and display
//! them through Proofread's common review pipeline.
//!
//! The plugin is separately supplied from the repository's fixture directory
//! into a temporary plugin directory; nothing is embedded in the host. The
//! production window, plugin sheet, source selector, history list, detail
//! region, comparison tool selector, and the plugin's native components are the
//! ones the application ships. Changing the plugin's own data changes the
//! visible review without rebuilding the host.

use crate::support;
use proofread_ui_repositories::identity as history_identity;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_review::{ComparisonId, ReviewId};
use proofread_sample::SampleReview;

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";
const PROVIDER: &str = "fixture-forge";
const CONTRIBUTION: &str = "artifact-diff";

/// The palette command that shows the fixture forge's reviews, and its row.
const PROVIDER_COMMAND: &str = "Source: Fixture forge";
const PROVIDER_ROW: &str = "source/fixture-forge";

/// The translated identities of the fixture's supplied comparisons.
const REVIEW_12: &str = "forge/fixture-forge/review/octo/proofread#12";
const REVIEW_13: &str = "forge/fixture-forge/review/octo/proofread#13";
const COMPARISON_V1: &str = "forge/fixture-forge/comparison/review-12/v1";
const COMPARISON_V2: &str = "forge/fixture-forge/comparison/review-12/v2";
const COMPARISON_EMPTY: &str = "forge/fixture-forge/comparison/review-13/empty";

/// A line only the plugin's second supplied version of `docs/forge.md` has.
const SUPPLIED_LINE: &str = "- The plugin computed this review data.";

/// Whether any rendered element with this accessible label is visible.
///
/// Split mode renders an unchanged line once per side, so a source line can
/// have more than one registration.
fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

/// The path and media the fixture's forge provider declares for its artifact.
const FORGE_RECORD_PATH: &str = "fixtures/forge.record";

const RECORD_MEDIA: &str = proofread_sample::REVIEW_RECORD_MEDIA;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with copies of the repository's fixture files.
struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-forge-reviews-{}-{}",
            process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let plugins = base.join("plugins");
        fs::create_dir_all(&plugins).expect("create the temporary plugin directory");
        copy_directory(
            &fixture("comparison-plugin"),
            &plugins.join("comparison-plugin"),
        );
        Self { base }
    }

    fn sources(&self) -> ExtensionSources {
        ExtensionSources::at(self.base.join("plugins"), self.base.join("data"))
    }

    fn entry(&self) -> PathBuf {
        self.base.join("plugins/comparison-plugin/main.js")
    }

    /// Rewrite the separately supplied plugin entry with one edit.
    fn rewrite(&self, change: impl FnOnce(&str) -> String) {
        let path = self.entry();
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        let changed = change(&source);
        assert_ne!(source, changed, "the rewrite must change the fixture");
        fs::write(&path, changed).expect("rewrite the fixture entry");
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
    support::open_app(cx, support::Entry::Sources(fixtures.sources()))
}

fn row(id: &str) -> gpui_kit::ElementId {
    history_identity::commit_row(&ComparisonId::new(id))
}

fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Open sample review");
    window.render_frame(cx);
    window.render_frame(cx);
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

/// Select the fixture's forge source through the production source selector.
///
/// The first frame after the selection shows the source's loading state; the
/// plugin answers later in that same frame, and the host asks for the frame
/// that displays the reviews.
fn select_provider(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, PROVIDER_COMMAND);
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Open the sample, approve the fixture, and select its forge source.
fn forge_source_on(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    // The sheet is closed once its closing has been processed, so the palette
    // is opened in a window update of its own.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert!(
            support::command_label(window, cx, "Fixture forge", PROVIDER_ROW).is_some(),
            "the declared forge provider is offered as a source"
        );
        select_provider(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// The fixture's own `PRR1` record format, written here independently of the
/// plugin so the digests are an outside oracle.
fn record(fields: &[(&str, &str)]) -> Vec<u8> {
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

const RECORD_V1: &[(&str, &str)] = &[
    ("title", "Fixture forge review record"),
    ("status", "draft"),
    ("reviewers", "2"),
];

const RECORD_V2: &[(&str, &str)] = &[
    ("title", "Fixture forge review record"),
    ("status", "review"),
    ("reviewers", "3"),
    ("owner", "grace"),
];

#[gpui_kit::test]
fn selecting_the_fixture_forge_source_lists_the_reviews_and_comparisons_it_supplies(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert!(support::command_label(window, cx, "Fixture forge", PROVIDER_ROW).is_some());

        // The fixture plugin answers within the frame of the selection, so the
        // source's waiting message cannot be seen after a key press (which
        // draws frames of its own); a pull request opened from an address,
        // which the endpoint answers later, shows its message in
        // `github_pull_request`.
        support::run_command(window, cx, PROVIDER_COMMAND);
        // The plugin answers during that frame; the next frame displays it.
        window.render_frame(cx);
        window.render_frame(cx);
        // With a review on screen the outline returns and the provider's groups
        // become available.
        assert!(
            window.find("proofread-groups").visible(),
            "the outline returns once there is a review to organize"
        );
        assert!(
            window.try_find("proofread-groups-loading").is_none(),
            "the provider answered within the frame, so nothing is left pending"
        );

        assert_eq!(
            window.find("proofread-context").label(),
            Some("Fixture forge")
        );
        assert_eq!(
            window.find("proofread-extension-notice").label(),
            Some("Extension data")
        );
        assert!(window.try_find("proofread-sample-notice").is_none());

        // Each review states its own identity, title, and context.
        let review = window.find(history_identity::review_group(REVIEW_12));
        assert_eq!(review.role(), Some(Role::Group));
        assert!(review.visible());
        let label = review.label().unwrap_or_default().to_string();
        assert!(
            label.contains("octo/proofread#12")
                && label.contains("Add the forge review fixture")
                && label.contains("Ada Lovelace")
                && label.contains("main ← forge/review-12"),
            "the review names its identity, title and context: {label}"
        );
        assert_eq!(
            window
                .find(history_identity::review_title(REVIEW_12))
                .label(),
            Some("Add the forge review fixture")
        );
        assert!(
            window
                .find(history_identity::review_context(REVIEW_13))
                .label()
                .unwrap_or_default()
                .contains("octo/proofread#13")
        );

        // Both reviews' comparisons are selectable, in the plugin's order.
        for id in [COMPARISON_V1, COMPARISON_V2, COMPARISON_EMPTY] {
            assert!(
                window.find(row(id)).visible(),
                "the supplied comparison {id} is listed"
            );
        }
        assert_eq!(
            window.find(row(COMPARISON_V1)).label(),
            Some("main@1a2b3c4 → review-12@5d6e7f8")
        );
        assert_eq!(
            window.find(row(COMPARISON_EMPTY)).label(),
            Some("main@9a0b1c2 → backport/empty")
        );

        // The built-in sample remains one selection away.
        assert_eq!(
            support::command_label(window, cx, "sample", "open-sample").as_deref(),
            Some("Open sample review"),
            "the built-in sample is one command away"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let providers = host.forge_providers();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id(), PROVIDER);
        assert_eq!(providers[0].title(), "Fixture forge");
        assert_eq!(host.forge_selected().as_deref(), Some(PROVIDER));
        assert!(host.forge_error().is_none());
        let reviews = host.forge_reviews().expect("the plugin supplied reviews");
        assert_eq!(reviews.source().title(), "Fixture forge");
        assert_eq!(reviews.reviews().len(), 2);
        assert_eq!(
            reviews.reviews()[0].metadata().id(),
            &ReviewId::new(REVIEW_12)
        );
        assert_eq!(reviews.reviews()[0].comparisons().len(), 2);
        assert_eq!(
            reviews
                .comparison(&ComparisonId::new(COMPARISON_V1))
                .map(|comparison| comparison.files().len()),
            Some(2)
        );
    });
}

#[gpui_kit::test]
fn a_listed_forge_review_has_no_github_discussion_to_claim_or_deny(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, _view) = open(cx, &fixtures);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, PROVIDER_COMMAND);
        window.render_frame(cx);
    })
    .expect("select the fixture source");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        // The discussion belongs to a pull request opened from its address; a
        // provider's list of reviews has none, and says nothing about one.
        for id in [
            "proofread-discussion-unsupported",
            "proofread-discussion-failed",
        ] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
    })
    .expect("no discussion state");
}

#[gpui_kit::test]
fn a_supplied_comparison_displays_through_the_common_pipeline_and_its_artifact_through_the_tool(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);
    forge_source_on(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        window.click(row(COMPARISON_V1), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        // The detail region states the review it belongs to and the explicit
        // snapshot pair, then draws the same built-in text comparison as any
        // other source.
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the forge review fixture")
        );
        // The row names the review as a person does; the provider's own id and
        // context line are within reach under Context, whole.
        assert!(
            window
                .find("proofread-review-detail")
                .label()
                .is_some_and(|label| label.starts_with("#12"))
        );
        assert!(window.try_find("proofread-review-id").is_none());
        window.click("proofread-review-description-toggle", cx);
        window.render_frame(cx);
        assert_eq!(window.find("proofread-review-id").label(), Some(REVIEW_12));
        assert_eq!(
            window.find("proofread-review-context").label(),
            Some("open · Ada Lovelace · main ← forge/review-12")
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some("main@1a2b3c4 → review-12@5d6e7f8")
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2")
        );
        assert!(
            window.find(row(COMPARISON_V1)).selected() == Some(true),
            "the history selection follows the clicked comparison"
        );

        // The built-in text route draws the plugin-supplied text content.
        assert!(window.find("proofread-previous-file").visible());
        assert!(
            window.try_find("proofread-unsupported-artifacts").is_none(),
            "no band above the diff: the artifact says so once, at its own file"
        );
    })
    .unwrap();

    // Move to the artifact and select the plugin's comparison tool: it parses
    // the bytes the forge provider supplied, through the same bridge the
    // sample's artifact uses.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 2")
        );
        let reason = window
            .find(format!("proofread-no-text-diff/{FORGE_RECORD_PATH}"))
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            reason.contains("no text diff"),
            "the structured artifact is named, not presented as empty changes: {reason}"
        );
        assert!(
            reason.contains(RECORD_MEDIA),
            "the file's header names the artifact media type: {reason}"
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let result = window.find("proofread-plugin-comparison");
        assert!(
            result.visible(),
            "the plugin computed on the supplied artifact"
        );
        let summary = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            summary.contains(FORGE_RECORD_PATH) && summary.contains("3 changed fields"),
            "the plugin parsed the supplied PRR1 bytes: {summary}"
        );
        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            digests,
            format!(
                "original {} · modified {}",
                fnv1a_hex(&record(RECORD_V1)),
                fnv1a_hex(&record(RECORD_V2))
            ),
            "the compared bytes are exactly the ones the forge provider supplied"
        );

        // The text route remains available beside it.
        assert!(window.find("proofread-comparison-tool-text").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the forge artifact result");
        assert_eq!(result.path(), FORGE_RECORD_PATH);
        assert_eq!(result.original_digest(), fnv1a_hex(&record(RECORD_V1)));
        assert_eq!(result.modified_digest(), fnv1a_hex(&record(RECORD_V2)));
    });
}

#[gpui_kit::test]
fn the_forge_source_and_its_comparisons_are_reachable_from_the_keyboard(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        // The sidebar sits before the list column, and the title bar's Commands
        // control before the sidebar, so Shift-Tab from the review reaches the
        // sidebar, then the control that opens the palette, where the forge
        // source is a command.
        window.press("shift-tab", cx);
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));
        window.press("shift-tab", cx);
        assert_eq!(
            window.find("proofread-commands").focused(),
            Some(true),
            "the palette is reachable by keyboard from the title bar"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        window.input("Source: Fixture forge", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        window.render_frame(cx);

        assert_eq!(
            window.find("proofread-context").label(),
            Some("Fixture forge")
        );
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "selecting a source leaves the keyboard in its comparison list"
        );

        // Down selects the first supplied comparison, exactly as it selects a
        // commit in the built-in source, and shows it in the detail region.
        window.press("down", cx);
        assert_eq!(window.find(row(COMPARISON_V1)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the forge review fixture")
        );
        window.press("down", cx);
        assert_eq!(window.find(row(COMPARISON_V2)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some("review-12@5d6e7f8 → review-12@9a0b1c2")
        );
        window.press("end", cx);
        assert_eq!(window.find(row(COMPARISON_EMPTY)).selected(), Some(true));
        assert!(window.find("proofread-comparison-empty").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn changing_the_plugin_fixture_data_changes_the_visible_review_on_the_same_host(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);
    // Tall enough that the reading chrome (keys, summary of files without a text
    // diff) leaves the diff room for its lines.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(900.)),
    );
    forge_source_on(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        window.click(row(COMPARISON_V1), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the forge review fixture")
        );

        // Unload, change only the separately supplied script's review data,
        // and load it again with the same host binary.
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        fixtures.rewrite(|source| {
            source
                .replace(
                    "\"Add the forge review fixture\"",
                    "\"Add the renamed forge review fixture\"",
                )
                .replace(
                    "The plugin computed this review data.",
                    "The plugin supplied changed fixture data.",
                )
        });
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        select_provider(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Fixture forge")
        );
        assert!(
            window
                .find(history_identity::review_group(REVIEW_12))
                .label()
                .unwrap_or_default()
                .contains("Add the renamed forge review fixture"),
            "the history shows the plugin's new review title"
        );

        // The same comparison identity now carries the changed content: the
        // detail re-displays it rather than keeping the earlier copy.
        window.click(row(COMPARISON_V1), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the renamed forge review fixture")
        );
        assert!(
            window.find("proofread-file-indicator").visible(),
            "the comparison region is drawn for the changed content"
        );
        assert!(
            visible_label(window, "- The plugin supplied changed fixture data."),
            "the plugin's changed text content is displayed by the diff"
        );
        assert!(
            !visible_label(window, SUPPLIED_LINE),
            "the earlier copy of the comparison is not still displayed"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let reviews = host.forge_reviews().expect("the reloaded reviews");
        let comparison = reviews
            .comparison(&ComparisonId::new(COMPARISON_V1))
            .expect("the same comparison identity");
        let text = comparison.files()[0]
            .modified()
            .version()
            .expect("the text side exists")
            .content()
            .as_text()
            .expect("text content");
        assert!(
            text.contains("The plugin supplied changed fixture data."),
            "the review data is the plugin's, not the host's: {text}"
        );
    });
}

#[gpui_kit::test]
fn an_empty_answer_and_a_malformed_answer_are_shown_and_the_built_in_source_recovers(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, _view) = open(cx, &fixtures);
    forge_source_on(cx, handle);

    // An empty review list is a real answer, not a failure or a stuck load.
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        fixtures.rewrite(|source| source.replace("reviews: forgeReviews(),", "reviews: [],"));
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        select_provider(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let empty = window.find("proofread-forge-empty");
        assert_eq!(empty.role(), Some(Role::Status));
        assert!(empty.visible());
        assert!(
            empty.label().unwrap_or_default().contains("no reviews"),
            "the empty state says the source supplied none: {:?}",
            empty.label()
        );
        assert!(window.try_find("proofread-forge-loading").is_none());
        assert!(window.try_find(row(COMPARISON_V1)).is_none());

        // A malformed answer is refused by the host and named near the source.
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        fixtures.rewrite(|source| {
            source.replace(
                "schema: REVIEW_SET_SCHEMA,",
                "schema: \"proofread.forge-reviews/999\",",
            )
        });
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        select_provider(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let error = window.find("proofread-forge-error");
        assert_eq!(error.role(), Some(Role::Alert));
        assert!(error.visible());
        assert!(
            error.label().unwrap_or_default().contains("expected"),
            "the refusal names the contract: {:?}",
            error.label()
        );
        assert!(window.try_find("proofread-forge-empty").is_none());

        // The built-in sample is still the workspace's fallback.
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some(proofread_sample::SAMPLE_SOURCE_TITLE)
        );
        let first = SampleReview::new();
        let first_id = first.commits()[0].comparison().id().clone();
        assert_eq!(window.find(row(first_id.as_str())).selected(), Some(true));
        assert!(window.find("proofread-sample-notice").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn unloading_the_forge_plugin_leaves_a_clear_built_in_recovery(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);
    forge_source_on(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert!(window.find(row(COMPARISON_V1)).visible());
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let unloaded = window.find("proofread-forge-unloaded");
        assert_eq!(unloaded.role(), Some(Role::Alert));
        assert!(unloaded.visible());
        assert!(
            unloaded
                .label()
                .unwrap_or_default()
                .contains("no longer loaded"),
            "the recovery names what happened: {:?}",
            unloaded.label()
        );
        assert!(
            window.find("proofread-forge-recover").visible(),
            "the history offers the built-in source beside the message"
        );
        assert!(window.try_find(row(COMPARISON_V1)).is_none());
        assert_eq!(
            support::command_label(window, cx, "sample", "open-sample").as_deref(),
            Some("Open sample review"),
            "the palette offers the built-in source again"
        );

        // The recovery control opens the built-in sample through the same
        // production action.
        window.click("proofread-forge-recover", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some(proofread_sample::SAMPLE_SOURCE_TITLE)
        );
        let first = SampleReview::new();
        let first_id = first.commits()[0].comparison().id().clone();
        assert_eq!(window.find(row(first_id.as_str())).selected(), Some(true));
        assert!(window.find("proofread-sample-notice").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.forge_providers().is_empty());
        assert!(host.forge_reviews().is_none());
        assert!(host.forge_selected().is_none());
    });
}

#[gpui_kit::test]
fn selecting_an_empty_supplied_comparison_invalidates_the_previous_plugin_result(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);
    forge_source_on(cx, handle);

    // Produce a plugin result for the forge-supplied artifact.
    cx.update_window(handle, |_, window, cx| {
        window.click(row(COMPARISON_V1), cx);
        window.render_frame(cx);
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.find("proofread-plugin-comparison").visible());
    })
    .unwrap();
    cx.update(|cx| {
        assert!(
            view.read(cx)
                .extensions()
                .read(cx)
                .comparison_result()
                .is_some()
        );
    });

    // Select the supplied comparison that has no changed files: the detail
    // says so, and the previous comparison's plugin work is gone.
    cx.update_window(handle, |_, window, cx| {
        window.click(row(COMPARISON_EMPTY), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let empty = window.find("proofread-comparison-empty");
        assert_eq!(empty.role(), Some(Role::Status));
        assert!(empty.visible());
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some("main@9a0b1c2 → backport/empty")
        );
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the earlier artifact's result is not displayed under an empty comparison"
        );
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "an empty comparison is not a plugin failure"
        );
        assert!(
            window.try_find("proofread-file-indicator").is_none(),
            "an empty comparison does not claim a file position"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(
            host.comparison_result().is_none(),
            "the replaced comparison's plugin result is not retained"
        );
        assert!(host.comparison_error().is_none());
    });
}

#[gpui_kit::test]
fn the_forge_source_controls_stay_usable_at_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, _view) = open(cx, &fixtures);
    forge_source_on(cx, handle);

    assert_minimum_forge_surfaces(cx, handle);

    let zoomed = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(zoomed.width, gpui_kit::px(1000.));
    assert_eq!(zoomed.height, gpui_kit::px(700.));
    assert_minimum_forge_surfaces(cx, handle);
}

fn assert_minimum_forge_surfaces(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let chrome = window.find("proofread-titlebar");
        let commands = window.find("proofread-commands");
        assert!(commands.visible(), "the palette control stays visible");
        assert!(
            commands.bounds().left() >= chrome.bounds().left()
                && commands.bounds().right() <= chrome.bounds().right() + gpui_kit::px(1.),
            "the palette control stays inside the chrome band"
        );
        assert!(
            support::command_label(window, cx, "Fixture forge", PROVIDER_ROW).is_some(),
            "the forge source stays one command away"
        );
        assert!(window.find(row(COMPARISON_V1)).visible());
        assert!(
            window
                .find(history_identity::review_group(REVIEW_12))
                .visible(),
            "a review's identity and context stay visible"
        );
    })
    .expect("render the minimum-size Proofread window");
}
