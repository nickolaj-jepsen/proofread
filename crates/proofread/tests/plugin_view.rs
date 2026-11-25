//! UI integration tests: the production Proofread window discovers a separately
//! supplied fixture plugin, shows what it asks for before running anything,
//! and mounts its script view only after an explicit approval.
//!
//! These exercise the production approval and mounting surfaces. The plugin's
//! own pixels are proved separately by the packaged real-window smoke; the
//! script surface does not opt into headless observation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::TestWindowExt as _;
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

/// Open the plugin sheet through its production chrome command.
fn open_plugins(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-plugins", cx);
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
        assert_eq!(
            slot.bounds().size.height,
            PLUGIN_SLOT_HEIGHT.to_pixels(window.rem_size()),
            "the plugin view draws in a bounded band, not the whole workspace"
        );

        let detail = window.find("proofread-detail-pane");
        assert!(slot.bounds().top() >= detail.bounds().top());
        assert!(slot.bounds().bottom() <= detail.bounds().bottom());

        // The built-in workspace is still there; the plugin is a detail region.
        assert!(window.find("proofread-detail-empty").visible());
        assert!(window.find("proofread-history-pane").visible());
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
        window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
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
        window.click(format!("plugin-deny-{NETWORK}"), cx);
        assert_eq!(
            label_of(window, "plugin-status", NETWORK),
            "Denied — no code has run"
        );
        assert!(window.try_find("proofread-plugin-slot").is_none());
    })
    .unwrap();
}
