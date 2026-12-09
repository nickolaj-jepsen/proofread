//! UI integration tests: one approved fixture supplies all three contribution
//! families at once — a forge provider, a comparison tool, and a grouping
//! provider — and the production workspace uses each of them on the same
//! review.
//!
//! The plugin is separately supplied from the repository's fixture directory;
//! nothing about its reviews, artifact computation, or groups is embedded in
//! the host. Expected review, comparison, record, and group data is derived
//! here from the fixture's documented data, independently of the bridge.

use crate::support;
use proofread_ui_repositories::identity as history_identity;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_review::GroupId;

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";
/// The palette command that shows the fixture forge's reviews, and its row.
const FORGE_COMMAND: &str = "Source: Fixture forge";
const FORGE_ROW: &str = "source/fixture-forge";
const CONTRIBUTION: &str = "artifact-diff";

const COMPARISON_12_V1: &str = "forge/fixture-forge/comparison/review-12/v1";
const COMPARISON_12_V2: &str = "forge/fixture-forge/comparison/review-12/v2";
const COMPARISON_13_EMPTY: &str = "forge/fixture-forge/comparison/review-13/empty";

/// The explicit snapshot pair the fixture supplies for `review-12/v1`.
const V1_TARGET: &str = "main@1a2b3c4 → review-12@5d6e7f8";
/// The explicit snapshot pair the fixture supplies for `review-12/v2`.
const V2_TARGET: &str = "review-12@5d6e7f8 → review-12@9a0b1c2";

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with a copy of the repository's fixture.
struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-families-{}-{}",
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

/// Draw one frame inside its own application update.
///
/// The platform draws every frame inside its own `App::update` and applies the
/// effects that update queued when it ends. A single test closure that draws,
/// clicks, reads and asserts keeps those effects queued until it returns, so a
/// completion the application only reaches between frames — an answer stored
/// during a draw, the notification it defers, the observers that notification
/// wakes, the frame that shows what they produced — cannot be observed at all.
/// Drawing each frame in its own update keeps the same number of frames as
/// before and mirrors the boundary a real window has.
fn frame(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .expect("render the Proofread window");
}

/// Draw `count` frames, each one in its own application update.
fn frames(cx: &mut TestAppContext, handle: AnyWindowHandle, count: usize) {
    for _ in 0..count {
        frame(cx, handle);
    }
}

/// Run one user command inside its own application update.
fn act(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    command: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    cx.update_window(handle, |_, window, cx| command(window, cx))
        .expect("act on the Proofread window");
}

/// Observe the last completed frame without drawing another one.
fn observe<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    read: impl FnOnce(&gpui_kit::Window) -> R,
) -> R {
    cx.update_window(handle, |_, window, _| read(window))
        .expect("observe the Proofread window")
}

/// Open the built-in sample through the production command.
fn open_sample(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    act(cx, handle, |window, cx| {
        support::run_command(window, cx, "Open sample review");
    });
    frames(cx, handle, 2);
}

/// Approve the fixture once through the production plugin sheet.
fn approve_fixture(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    act(cx, handle, |window, cx| {
        support::run_command(window, cx, "Plugins");
    });
    frame(cx, handle);
    act(cx, handle, |window, cx| {
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
    });
    frame(cx, handle);
    act(cx, handle, |window, cx| {
        window.click("plugins-close", cx);
    });
    // A plugin answer arrives during a frame and the host asks for the frame
    // that displays it; groups take one more materialization of the plugin
    // view.
    frames(cx, handle, 4);
}

fn select_provider(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    act(cx, handle, |window, cx| {
        support::run_command(window, cx, FORGE_COMMAND);
    });
    frames(cx, handle, 4);
}

fn comparison_row(id: &str) -> gpui_kit::ElementId {
    history_identity::commit_row(&proofread_review::ComparisonId::new(id))
}

fn group_row(id: &str) -> gpui_kit::ElementId {
    proofread::identity::group_row(&GroupId::new(id))
}

fn strip_label(window: &gpui_kit::Window) -> String {
    window
        .find("proofread-group-member")
        .label()
        .expect("the destination strip names the shown destination")
        .to_string()
}

fn shown_target(window: &gpui_kit::Window) -> String {
    window
        .find("proofread-comparison-target")
        .label()
        .unwrap_or_default()
        .to_string()
}

fn file_indicator(window: &gpui_kit::Window) -> String {
    window
        .find("proofread-file-indicator")
        .label()
        .unwrap_or_default()
        .to_string()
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

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

#[gpui_kit::test]
fn one_approval_supplies_forge_reviews_artifact_computation_and_ordered_groups(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);

    frames(cx, handle, 2);
    open_sample(cx, handle);
    approve_fixture(cx, handle);

    // ONE approval: the source selector, the comparison tool, and the review
    // outline are all offered, and the sample is organized too.
    act(cx, handle, |window, cx| {
        assert!(
            support::command_label(window, cx, "Fixture forge", FORGE_ROW).is_some(),
            "the forge provider is offered as a source"
        );
        assert!(
            window
                .find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .visible(),
            "the comparison tool is offered"
        );
        assert!(
            window.find("proofread-groups").visible(),
            "the grouping provider organizes the sample review"
        );
    });

    select_provider(cx, handle);
    observe(cx, handle, |window| {
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Fixture forge")
        );
        // The forge reviews for this source are listed, including the empty
        // backport review (whose header row the history draws).
        assert!(window.find(comparison_row(COMPARISON_12_V1)).visible());
        assert!(window.find(comparison_row(COMPARISON_12_V2)).visible());
        assert!(window.find(comparison_row(COMPARISON_13_EMPTY)).visible());
    });

    // The outline is generated by the plugin over THIS source: provider
    // order, titles, and the explanation naming the supplied source.
    observe(cx, handle, |window| {
        let expected_groups = ["notes", "records", "everything"];
        let tops: Vec<_> = expected_groups
            .iter()
            .map(|id| window.find(group_row(id)).bounds().top())
            .collect();
        assert!(
            tops.windows(2).all(|pair| pair[0] < pair[1]),
            "the provider's order is displayed as supplied"
        );
        assert!(
            window.try_find(group_row("source")).is_none(),
            "a topic with no matching file contributes no group"
        );
    });
    act(cx, handle, |window, cx| {
        window.click(group_row("everything"), cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        let explanation = window
            .find("proofread-group-explanation")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            explanation.contains("forge/fixture-forge")
                && explanation.contains("2 comparisons")
                && explanation.contains("revision 1"),
            "the explanation is the plugin's own, computed from the supplied review: {explanation}"
        );
    });

    // Member navigation reaches the comparison's second file and the other
    // comparison's own snapshot pair.
    observe(cx, handle, |window| {
        assert_eq!(shown_target(window), V1_TARGET);
        assert_eq!(file_indicator(window), "File 1 of 2");
        assert!(
            strip_label(window).starts_with("Destination 1 of 3"),
            "the strip counts the group's destinations: {}",
            strip_label(window)
        );
    });
    act(cx, handle, |window, cx| {
        window.click("proofread-next-group-member", cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(shown_target(window), V1_TARGET);
        assert_eq!(
            file_indicator(window),
            "File 2 of 2",
            "the second file of the same comparison is reachable"
        );
        assert!(
            strip_label(window).contains("fixtures/forge.record"),
            "the strip names the artifact file: {}",
            strip_label(window)
        );
    });
    act(cx, handle, |window, cx| {
        window.click("proofread-next-group-member", cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(
            shown_target(window),
            V2_TARGET,
            "the group's other comparison has its own snapshot pair"
        );
        assert_eq!(file_indicator(window), "File 1 of 1");
    });

    // Overlap inside ONE comparison: two groups select different files of
    // review-12/v1.
    act(cx, handle, |window, cx| {
        window.click(group_row("notes"), cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(shown_target(window), V1_TARGET);
        assert_eq!(file_indicator(window), "File 1 of 2");
    });
    act(cx, handle, |window, cx| {
        window.click(group_row("records"), cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(
            shown_target(window),
            V1_TARGET,
            "both groups reference the same comparison"
        );
        assert_eq!(
            file_indicator(window),
            "File 2 of 2",
            "the records group selects the artifact file of that comparison"
        );
    });

    // The artifact is prepared for the plugin on GPUI's background executor;
    // let that work finish before asking the tool to compute it.
    cx.run_until_parked();
    // Give the plugin slot room for the whole computed result: its rows scroll
    // in a bounded region, and this assertion is about the rows themselves.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(900.)),
    );

    act(cx, handle, |window, cx| {
        window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
    });
    frames(cx, handle, 4);

    // The plugin computes the artifact with its own parser: the result is
    // the record fields, and the digests match an outside oracle.
    observe(cx, handle, |window| {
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
            "the artifact was computed from the supplied sides"
        );
        // The plugin's rows live in the bounded, scrollable result list of the
        // plugin slot, so a row can sit below its fold; assert the row the
        // plugin computed is present in the production surface, with the
        // digests above proving it came from the supplied record bytes.
        assert!(
            window
                .find_all_by_label("status: draft → review")
                .iter()
                .any(|row| row.label().is_some()),
            "the plugin parsed the supplied record"
        );
    });

    // Switching the comparison tool does not redirect the group: the
    // selected group and destination still name the same comparison/file.
    let before = observe(cx, handle, strip_label);
    act(cx, handle, |window, cx| {
        window.click("proofread-comparison-tool-text", cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(
            window.find(group_row("records")).selected(),
            Some(true),
            "the selected group survives a tool switch"
        );
        assert_eq!(strip_label(window), before);
        assert_eq!(shown_target(window), V1_TARGET);
        assert_eq!(file_indicator(window), "File 2 of 2");
    });

    // Returning to the sample re-offers groups over the sample, and the
    // reused group identity now resolves only against sample content.
    act(cx, handle, |window, cx| {
        support::run_command(window, cx, "Open sample review");
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert!(
            window.find("proofread-sample-notice").visible(),
            "the chrome says the sample is shown"
        );
        assert!(
            window.try_find(comparison_row(COMPARISON_12_V1)).is_none(),
            "forge comparisons are not listed under the sample"
        );
    });
    act(cx, handle, |window, cx| {
        window.click(group_row("everything"), cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        let sample_target = shown_target(window);
        assert!(
            sample_target.contains("Empty baseline") || sample_target.contains("Parent of"),
            "the group resolved against the sample's own comparisons: {sample_target}"
        );
        assert_ne!(sample_target, V1_TARGET);
    });

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(host.forge_providers().len(), 1);
        assert_eq!(host.comparison_tools().len(), 1);
        let state = host.grouping_state();
        assert_eq!(state.provider_id(), Some("fixture-groups"));
        let groups = state.groups().expect("the sample's groups");
        assert!(
            groups.len() >= 3,
            "the same provider groups the sample too: {}",
            groups.len()
        );
    });
}

#[gpui_kit::test]
fn unloading_the_one_plugin_clears_all_three_families_and_the_sample_recovers(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);

    frames(cx, handle, 2);
    open_sample(cx, handle);
    approve_fixture(cx, handle);
    select_provider(cx, handle);
    observe(cx, handle, |window| {
        assert!(window.find("proofread-groups").visible());
    });
    act(cx, handle, |window, cx| {
        window.click(group_row("everything"), cx);
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(shown_target(window), V1_TARGET);
    });

    act(cx, handle, |window, cx| {
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
    });
    frames(cx, handle, 2);

    // Every family the plugin contributed is gone: its source, its tool,
    // and its outline. The built-in text comparison remains selected.
    act(cx, handle, |window, cx| {
        assert!(
            support::command_label(window, cx, "Fixture forge", FORGE_ROW).is_none(),
            "the forge source is no longer offered"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "the comparison tool is no longer offered"
        );
        assert!(
            window.try_find("proofread-groups").is_none(),
            "the outline is no longer offered"
        );
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "only the built-in tool is left, so there is nothing to choose"
        );
    });

    // Opening the sample through its production command recovers a usable
    // workspace.
    act(cx, handle, |window, cx| {
        support::run_command(window, cx, "Open sample review");
    });
    frames(cx, handle, 2);
    observe(cx, handle, |window| {
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert!(window.find("proofread-sample-notice").visible());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window
                .find(history_identity::commit_row(
                    &proofread_review::ComparisonId::new("sample/commit/4f2a1c9")
                ))
                .visible(),
            "the sample's comparisons are listed again"
        );
    });

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.forge_providers().is_empty());
        assert!(host.comparison_tools().is_empty());
        assert!(!host.grouping_state().is_available());
    });
}

#[gpui_kit::test]
fn a_plugin_answer_settles_without_a_redraw_loop(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, _view) = open(cx, &fixtures);

    frames(cx, handle, 2);
    open_sample(cx, handle);
    approve_fixture(cx, handle);
    select_provider(cx, handle);

    // A self-sustaining "stored data asks for another frame" loop would keep
    // the executor busy here: parking has to finish on its own.
    cx.run_until_parked();
    let first = cx
        .update_window(handle, |_, window, _| {
            (
                window
                    .find("proofread-groups-count")
                    .label()
                    .unwrap_or_default()
                    .to_string(),
                window.find(group_row("everything")).bounds().top(),
            )
        })
        .unwrap();
    cx.run_until_parked();
    cx.run_until_parked();
    let settled = cx
        .update_window(handle, |_, window, _| {
            (
                window
                    .find("proofread-groups-count")
                    .label()
                    .unwrap_or_default()
                    .to_string(),
                window.find(group_row("everything")).bounds().top(),
            )
        })
        .unwrap();
    assert_eq!(
        first, settled,
        "the outline is stable once the plugin answered"
    );
    assert!(
        cx.update_window(handle, |_, window, _| window
            .find(comparison_row(COMPARISON_12_V1))
            .visible())
            .unwrap(),
        "the forge reviews are displayed without another user action"
    );
}
