//! UI integration tests: the production Proofread window discovers a separately
//! supplied fixture plugin, shows what it asks for before running anything,
//! and mounts its script view only after an explicit approval.
//!
//! These exercise the production approval and mounting surfaces. The plugin's
//! own pixels are proved separately by the packaged real-window smoke; the
//! script surface does not opt into headless observation.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::ElementSnapshot;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_extensions::{ExtensionHost, PLUGIN_SLOT_HEIGHT, PluginStatus};

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with copies of the repository's fixture files.
///
/// The host reads these files at runtime; nothing here is embedded in the
/// binary, and the test never points the host at the repository's own copy.
struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new(names: &[&str]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-view-{}-{}",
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

/// Find one plugin-sheet element by its prefix and plugin id.
fn find_id(window: &gpui_kit::Window, prefix: &str, id: &str) -> gpui_kit::test::ElementSnapshot {
    window.find(format!("{prefix}-{id}"))
}

/// The accessible label of one plugin-sheet element.
fn label_of(window: &gpui_kit::Window, prefix: &str, id: &str) -> String {
    find_id(window, prefix, id)
        .label()
        .unwrap_or_default()
        .to_string()
}

/// Click a sheet button the way a reviewer does when its row is below the fold:
/// scroll the list until the button clears the sheet's footer.
fn click_in_sheet(
    window: &mut gpui_kit::Window,
    button: String,
    row_name: String,
    cx: &mut gpui_kit::App,
) {
    for _ in 0..8 {
        let footer = window.find("plugins-close").bounds().top();
        if window
            .try_find(button.clone())
            .is_some_and(|b| b.visible() && b.bounds().bottom() + gpui_kit::px(24.) < footer)
        {
            break;
        }
        window.scroll(
            row_name.clone(),
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-200.))),
            cx,
        );
        window.render_frame(cx);
    }
    window.click(button, cx);
}

/// Open the plugin sheet through its production chrome command.
fn open_plugins(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Plugins");
    window.render_frame(cx);
}

#[gpui_kit::test]
fn discovery_presents_identity_and_requests_before_anything_runs(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Discovery is inert: no plugin view exists before approval.
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "a discovered plugin must not be mounted before approval"
        );

        open_plugins(window, cx);

        let row = find_id(window, "plugin-row", FIXTURE_ID);
        assert!(row.visible());
        assert_eq!(
            label_of(window, "plugin-name", FIXTURE_ID),
            "Fixture comparison"
        );
        assert_eq!(
            label_of(window, "plugin-identity", FIXTURE_ID),
            "dev.proofread.fixture.comparison 0.1.0"
        );
        assert_eq!(
            label_of(window, "plugin-requests", FIXTURE_ID),
            "storage: its own"
        );
        assert_eq!(label_of(window, "plugin-status", FIXTURE_ID), "Not loaded");
        assert_eq!(
            window.find("plugins-directory").label(),
            Some(fixtures.base.join("plugins").display().to_string().as_str())
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn denying_approval_leaves_the_plugin_unexecuted(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);

        window.click(format!("plugin-deny-{FIXTURE_ID}"), cx);
        assert_eq!(
            label_of(window, "plugin-status", FIXTURE_ID),
            "Denied — no code has run"
        );
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "denying approval must not mount anything"
        );

        // The host stays usable: the sheet closes and reopens with the
        // decision still visible and still nothing running.
        window.click("plugins-close", cx);
        window.render_frame(cx);
        assert!(window.try_find("dialog").is_none(), "the sheet closes");

        open_plugins(window, cx);
        assert_eq!(
            label_of(window, "plugin-status", FIXTURE_ID),
            "Denied — no code has run"
        );
        assert!(find_id(window, "plugin-row", FIXTURE_ID).visible());
        assert!(window.try_find("proofread-plugin-slot").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn approving_mounts_the_script_view_in_the_bounded_slot(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);

        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);

        assert_eq!(label_of(window, "plugin-status", FIXTURE_ID), "Loaded");

        let slot = window.find("proofread-plugin-slot");
        assert_eq!(slot.role(), Some(Role::Region));
        assert_eq!(slot.label(), Some("Plugin view: Fixture comparison"));
        assert!(slot.visible());
        assert!(
            slot.bounds().size.height <= PLUGIN_SLOT_HEIGHT.to_pixels(window.rem_size()),
            "the plugin view draws in a bounded band, not the whole workspace"
        );

        let detail = window.find("proofread-main-area");
        assert!(slot.bounds().top() >= detail.bounds().top());
        assert!(slot.bounds().bottom() <= detail.bounds().bottom());

        // The built-in workspace is still there; the plugin is a detail region.
        assert!(window.find("proofread-detail-empty").visible());
        assert!(window.find("proofread-list-column").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host: &ExtensionHost = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert_eq!(host.status(FIXTURE_ID), PluginStatus::Loaded);
        assert!(host.failure().is_none());
    });
}

#[gpui_kit::test]
fn an_invalid_script_fails_visibly_and_the_host_recovers(cx: &mut TestAppContext) {
    const BROKEN: &str = "dev.proofread.fixture.broken";
    let fixtures = Fixtures::new(&["broken-plugin", "comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);

        window.click(format!("plugin-approve-{BROKEN}"), cx);
        window.render_frame(cx);
        assert_eq!(label_of(window, "plugin-status", BROKEN), "Couldn't load");
        assert!(window.try_find("proofread-plugin-slot").is_none());

        window.click("plugins-close", cx);
        window.render_frame(cx);

        // The failure is reported where the view would have been, with the
        // runtime's own diagnostic, and the host is still usable.
        let error = window.find("proofread-plugin-error");
        assert_eq!(error.role(), Some(Role::Alert));
        assert!(error.visible());
        let error_label = error.label().unwrap_or_default().to_string();
        assert!(
            error_label.contains("Couldn't load Broken fixture"),
            "unexpected failure label: {error_label}"
        );
        let message = window
            .find("proofread-plugin-error-message")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(!message.is_empty(), "the failure carries a diagnostic");

        window.click("proofread-plugin-error-dismiss", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-plugin-error").is_none());
        assert!(window.try_find("proofread-plugin-slot").is_none());

        // A later valid approval still works in the same host.
        open_plugins(window, cx);
        click_in_sheet(
            window,
            format!("plugin-approve-{FIXTURE_ID}"),
            format!("plugin-name-{FIXTURE_ID}"),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(label_of(window, "plugin-status", FIXTURE_ID), "Loaded");
        assert!(window.find("proofread-plugin-slot").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host: &ExtensionHost = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert_eq!(host.status(BROKEN), PluginStatus::Available);
    });
}

#[gpui_kit::test]
fn an_incompatible_manifest_is_reported_without_taking_the_host_down(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin", "incompatible-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);

        let problem = window.find("plugin-problem-0");
        assert_eq!(problem.role(), Some(Role::Alert));
        assert!(problem.visible());
        let label = problem.label().unwrap_or_default().to_string();
        assert!(
            label.contains("incompatible-plugin") && label.contains("requires gpui-shell 99.0.0"),
            "unexpected discovery diagnostic: {label}"
        );

        // The other fixture is unaffected and still loads through the same
        // production surface.
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert_eq!(label_of(window, "plugin-status", FIXTURE_ID), "Loaded");
        assert!(window.find("proofread-plugin-slot").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn unloading_restores_the_built_in_workspace_and_a_changed_plugin_loads_again(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert!(window.find("proofread-plugin-slot").visible());

        // Unload from the sheet's own row: the approval surface also owns the
        // decision to withdraw the plugin.
        window.click(format!("plugin-unload-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(window.find("proofread-detail-empty").visible());

        // Change the separately supplied fixture, then load it again with the
        // same host: no rebuild, and no hot reload involved.
        let entry = fixtures.base.join("plugins/comparison-plugin/main.js");
        let source = fs::read_to_string(&entry).expect("read the fixture entry");
        fs::write(&entry, source.replace("revision 1", "revision 2"))
            .expect("rewrite the fixture entry");
        window.click("plugins-close", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        open_plugins(window, cx);
        assert_eq!(
            label_of(window, "plugin-status", FIXTURE_ID),
            "Not loaded",
            "an unloaded plugin is available again"
        );
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert!(window.find("proofread-plugin-slot").visible());
        assert_eq!(label_of(window, "plugin-status", FIXTURE_ID), "Loaded");
    })
    .unwrap();
}

#[gpui_kit::test]
fn requested_authority_is_shown_in_full_before_any_execution(cx: &mut TestAppContext) {
    const NETWORK: &str = "dev.proofread.fixture.network";
    let fixtures = Fixtures::new(&["comparison-plugin", "network-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_plugins(window, cx);

        // Every class the manifest asks for is named before the plugin runs:
        // network hosts, filesystem roots, command execution, environment,
        // clipboard and process exit.
        let requests = label_of(window, "plugin-requests", NETWORK);
        for expected in [
            "network: api.example.com",
            "reads files: ${pluginDir}/assets",
            "runs commands: git",
            "environment: PROOFREAD_FIXTURE_TOKEN",
            "clipboard: read",
            "exit requests",
        ] {
            assert!(
                requests.contains(expected),
                "the sheet must show `{expected}`; it showed: {requests}"
            );
        }
        assert_eq!(label_of(window, "plugin-status", NETWORK), "Not loaded");
        assert!(window.try_find("proofread-plugin-slot").is_none());

        // Refusing it executes nothing, and no broader grant is hidden behind
        // the summary.
        click_in_sheet(
            window,
            format!("plugin-deny-{NETWORK}"),
            format!("plugin-name-{NETWORK}"),
            cx,
        );
        assert_eq!(
            label_of(window, "plugin-status", NETWORK),
            "Denied — no code has run"
        );
        assert!(window.try_find("proofread-plugin-slot").is_none());
    })
    .unwrap();
}

/// Whether any rendered element with this accessible label is visible.
///
/// Split mode renders a line once per side, so a source line can have more
/// than one registration.
fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

/// Click one observed element without knowing its id: its own identity is the
/// last element of the registered path.
fn click_observed(
    window: &mut gpui_kit::Window,
    element: &ElementSnapshot,
    cx: &mut gpui_kit::App,
) {
    let id = element
        .path()
        .last()
        .expect("an observed element has an identity")
        .clone();
    window.click(id, cx);
}

#[gpui_kit::test]
fn a_sample_review_and_an_approved_plugin_share_the_workspace(cx: &mut TestAppContext) {
    /// A source line added by the sample's second commit, from the ticket-03
    /// review tests: unique in the sample.
    const CHANGED_LINE: &str =
        "use gpui_kit::{App, Application, QuitMode, TitlebarOptions, WindowOptions};";

    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // Open the sample through its production command and select its second
        // commit, so the detail is a real metadata + split-source comparison.
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        window.render_frame(cx);
        let rows: Vec<ElementSnapshot> = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .filter(ElementSnapshot::visible)
            .collect();
        assert!(rows.len() >= 2, "the sample lists its commits");
        click_observed(window, &rows[1], cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let subject = window
            .find("proofread-commit-subject")
            .label()
            .expect("the selected commit has a subject")
            .to_string();
        let files = window
            .find("proofread-file-indicator")
            .label()
            .expect("the comparison indicates its file")
            .to_string();
        assert!(window.find("proofread-commit-metadata").visible());
        println!(
            "normal: metadata {:?} comparison {:?} file {:?} labels {}",
            window.find("proofread-commit-metadata").bounds(),
            window.find("proofread-comparison-region").bounds(),
            window.find("proofread-file-indicator").bounds(),
            window
                .find_all_by_label(CHANGED_LINE)
                .iter()
                .map(|element| (element.bounds(), element.visible()))
                .collect::<Vec<_>>()
                .len()
        );
        assert!(
            visible_label(window, CHANGED_LINE),
            "the selected comparison's split source is rendered"
        );

        // Approve the plugin through the production sheet, then close it.
        open_plugins(window, cx);
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        window.click("plugins-close", cx);
        window.render_frame(cx);

        // The sample comparison is untouched: metadata, source, file position
        // and the persistent selection all stay, and the plugin adds a bounded
        // region below the comparison rather than replacing it.
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject.as_str())
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some(files.as_str())
        );
        assert!(visible_label(window, CHANGED_LINE));
        let comparison = window.find("proofread-file-indicator");
        assert!(comparison.visible());
        let slot = window.find("proofread-plugin-slot");
        assert!(slot.visible());
        assert!(
            slot.bounds().size.height <= PLUGIN_SLOT_HEIGHT.to_pixels(window.rem_size()),
            "the plugin region stays bounded beside a real comparison"
        );
        assert!(
            slot.bounds().top() >= window.find("proofread-commit-metadata").bounds().bottom(),
            "the plugin region sits below the comparison's own surfaces"
        );
        let detail = window.find("proofread-main-area");
        assert!(slot.bounds().bottom() <= detail.bounds().bottom());
        assert!(
            window
                .try_find(format!("plugin-row-{FIXTURE_ID}"))
                .is_none(),
            "the sheet is closed; its rows are gone"
        );

        // The sheet is dismissed and the sample is still open: its own command
        // stays retired in the palette while the plugin command remains.
        assert!(window.try_find("dialog").is_none());
        assert_eq!(
            support::command_label(window, cx, "sample", "open-sample").as_deref(),
            Some("Open sample review · Unavailable: The sample review is already open.")
        );
        assert_eq!(
            support::command_label(window, cx, "plugins", "plugins").as_deref(),
            Some("Plugins…")
        );

        // Unloading the plugin restores the full sample detail; the comparison,
        // its selection and its navigation still work.
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject.as_str())
        );
        assert!(visible_label(window, CHANGED_LINE));
        assert_eq!(
            window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .filter(ElementSnapshot::visible)
                .nth(1)
                .and_then(|row| row.selected()),
            Some(true),
            "the persistent selection survives the plugin lifecycle"
        );

        // Sample keyboard navigation still works after the plugin lifecycle:
        // the history context moves the persistent selection with `up`.
        click_observed(window, &rows[0], cx);
        window.render_frame(cx);
        window.click("proofread-list-column", cx);
        window.press("up", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_ne!(
            window.find("proofread-commit-subject").label(),
            Some(subject.as_str()),
            "the history command moved to another comparison"
        );
        assert!(
            !visible_label(window, CHANGED_LINE),
            "the selected comparison's own source is what remains visible"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host: &ExtensionHost = view.read(cx).extensions().read(cx);
        assert!(host.loaded().is_none(), "unload freed the plugin view");
    });
}

#[gpui_kit::test]
fn a_plugin_stays_subordinate_at_the_minimum_window_with_a_sample_comparison(
    cx: &mut TestAppContext,
) {
    /// The first source line of the sample's second comparison, which stays on
    /// screen at the minimum window; changed lines below it are reached through
    /// the comparison's own region scrolling.
    const FIRST_FILE_LINE: &str = "//! Proofread's application composition boundary.";

    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample_and_second_commit(window, cx);
        approve_fixture(window, cx);
        window.render_frame(cx);
        assert!(visible_label(window, FIRST_FILE_LINE));
    })
    .unwrap();

    // The declared production minimum, with a plugin loaded: metadata, file
    // navigation and real source stay visible, and the slot gives up height
    // before the comparison does.
    assert_minimum_coexistence(cx, handle, FIRST_FILE_LINE);

    // The same contract at a representative zoom, where the minimum window and
    // every minimum height scale with the 20 px base font.
    let zoomed_minimum = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(zoomed_minimum.width, gpui_kit::px(1000.));
    assert_eq!(zoomed_minimum.height, gpui_kit::px(600.));
    assert_minimum_coexistence(cx, handle, FIRST_FILE_LINE);
}

/// Open the sample and select its second commit, whose first file has changed
/// source lines to keep on screen.
fn open_sample_and_second_commit(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Open sample review");
    window.render_frame(cx);
    window.render_frame(cx);
    let rows: Vec<ElementSnapshot> = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(ElementSnapshot::visible)
        .collect();
    click_observed(window, &rows[1], cx);
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Approve the fixture plugin through the sheet and dismiss it.
fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    open_plugins(window, cx);
    window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
    window.render_frame(cx);
    window.click("plugins-close", cx);
    window.render_frame(cx);
    // The Diff records its viewport on a paint and lays its rows out again;
    // give the uncovered comparison its frames back.
    window.render_frame(cx);
}

/// Assert the sample comparison and the plugin coexist at the current minimum
/// window, with every rem-based minimum resolved at `scale`.
fn assert_minimum_coexistence(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    first_file_line: &str,
) {
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let rem = window.rem_size();
        let metadata = window.find("proofread-commit-metadata");
        let slot = window.find("proofread-plugin-slot");
        let detail = window.find("proofread-main-area");
        let comparison = window.find("proofread-comparison-region");
        let expected_comparison_min = gpui_kit::rems(8.).to_pixels(rem);

        assert_eq!(window.viewport_size(), minimum);
        assert!(metadata.visible(), "commit metadata stays visible");
        assert!(window.find("proofread-main-area-header").visible());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window.find("proofread-next-file").visible(),
            "file navigation stays usable"
        );
        assert!(
            visible_label(window, first_file_line),
            "the comparison's actual source stays visible at the minimum window"
        );

        assert!(comparison.visible(), "the comparison keeps its region");
        assert!(
            comparison.bounds().size.height >= expected_comparison_min - gpui_kit::px(1.),
            "the comparison keeps its height floor: {:?} < {:?}",
            comparison.bounds().size.height,
            expected_comparison_min
        );
        assert!(slot.visible(), "the plugin region stays on screen");
        assert!(
            slot.bounds().top() >= metadata.bounds().bottom() - gpui_kit::px(1.),
            "the slot stays below the comparison's metadata"
        );
        assert!(
            slot.bounds().bottom() <= detail.bounds().bottom() + gpui_kit::px(1.),
            "slot {:?} must stay inside detail {:?}; comparison {:?}, metadata {:?}, rem {:?}",
            slot.bounds(),
            detail.bounds(),
            comparison.bounds(),
            metadata.bounds(),
            rem
        );
        assert!(
            slot.bounds().size.height <= gpui_kit::rems(18.).to_pixels(rem) + gpui_kit::px(1.),
            "the plugin region stays bounded"
        );
        // The comparison is the primary surface: it keeps at least half the
        // pane, and the plugin region takes what is left.
        assert!(
            comparison.bounds().size.height * 2.
                >= detail.bounds().size.height
                    - window
                        .find("proofread-main-area-header")
                        .bounds()
                        .size
                        .height
                    - gpui_kit::px(5.),
            "the comparison keeps half the pane's body: {:?} of {:?}",
            comparison.bounds().size.height,
            detail.bounds().size.height
        );
    })
    .expect("render the minimum-size Proofread window");
}
