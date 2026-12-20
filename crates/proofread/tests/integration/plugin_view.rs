use crate::support;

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

fn open(
    cx: &mut TestAppContext,
    fixtures: &Fixtures,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    support::open_app(cx, support::Entry::Sources(fixtures.sources()))
}

fn says(window: &gpui_kit::Window, part: &str, id: &str) -> String {
    support::plugin_page_says(window, part, id).unwrap_or_default()
}

fn is_there(window: &gpui_kit::Window, part: &str, id: &str) -> bool {
    window
        .try_find(format!("proofread-plugin-{part}/{id}"))
        .is_some()
}

#[gpui_kit::test]
fn discovery_presents_identity_and_requests_before_anything_runs(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "a discovered plugin must not be mounted before approval"
        );

        support::open_plugin_page(window, cx, FIXTURE_ID);
        assert_eq!(
            says(window, "identity", FIXTURE_ID),
            "Installed by you · dev.proofread.fixture.comparison · 0.1.0"
        );
        assert_eq!(
            says(window, "requests", FIXTURE_ID),
            "Keep saved data of its own"
        );
        assert_eq!(
            says(window, "state", FIXTURE_ID),
            "Fixture comparison is waiting for your approval. None of its code has run."
        );
        assert_eq!(
            says(window, "path", FIXTURE_ID),
            fixtures
                .base
                .join("plugins")
                .join("comparison-plugin")
                .display()
                .to_string()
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
        support::open_plugin_page(window, cx, FIXTURE_ID);
        window.click(format!("proofread-plugin-deny/{FIXTURE_ID}"), cx);
        window.render_frame(cx);
        assert_eq!(
            says(window, "state", FIXTURE_ID),
            "Not approved. None of its code has run."
        );
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "denying approval must not mount anything"
        );

        support::close_settings(window, cx);
        assert!(
            window.try_find("dialog").is_none(),
            "the settings are closed"
        );

        support::open_plugin_page(window, cx, FIXTURE_ID);
        assert_eq!(
            says(window, "state", FIXTURE_ID),
            "Not approved. None of its code has run."
        );
        assert!(!is_there(window, "deny", FIXTURE_ID));
        assert!(is_there(window, "approve", FIXTURE_ID));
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
        support::load_plugin(window, cx, FIXTURE_ID);
        assert!(support::plugin_is_on(window, FIXTURE_ID));
        support::close_settings(window, cx);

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
        support::load_plugin(window, cx, BROKEN);
        let failure = says(window, "failure", BROKEN);
        assert!(failure.starts_with("It could not be loaded: "), "{failure}");
        assert!(is_there(window, "retry", BROKEN));
        assert!(window.try_find("proofread-plugin-slot").is_none());
        support::close_settings(window, cx);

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

        support::load_plugin(window, cx, FIXTURE_ID);
        assert!(support::plugin_is_on(window, FIXTURE_ID));
        assert!(window.find("proofread-plugin-slot").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host: &ExtensionHost = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert_eq!(host.status(BROKEN), PluginStatus::Failed);
    });
}

#[gpui_kit::test]
fn an_incompatible_manifest_is_reported_without_taking_the_host_down(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["comparison-plugin", "incompatible-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "Plugins…");
        window.render_frame(cx);

        let problem = window.find("proofread-plugin-folder-problem/0");
        assert_eq!(problem.role(), Some(Role::Alert));
        assert!(problem.visible());
        let label = problem.label().unwrap_or_default().to_string();
        assert!(
            label.contains("incompatible-plugin")
                && label.contains("It cannot be loaded: it needs a newer Proofread."),
            "unexpected discovery diagnostic: {label}"
        );

        support::close_settings(window, cx);
        support::load_plugin(window, cx, FIXTURE_ID);
        assert!(support::plugin_is_on(window, FIXTURE_ID));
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
        support::approve_plugin(window, cx, FIXTURE_ID);
        assert!(window.find("proofread-plugin-slot").visible());

        support::turn_off_on_page(window, cx, FIXTURE_ID, support::Asked::No);
        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(window.find("proofread-detail-empty").visible());

        let entry = fixtures.base.join("plugins/comparison-plugin/main.js");
        let source = fs::read_to_string(&entry).expect("read the fixture entry");
        fs::write(&entry, source.replace("revision 1", "revision 2"))
            .expect("rewrite the fixture entry");
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        support::open_plugin_page(window, cx, FIXTURE_ID);
        assert!(
            !support::plugin_is_on(window, FIXTURE_ID) && !is_there(window, "approve", FIXTURE_ID),
            "a plugin that is off stays approved"
        );
        support::close_settings(window, cx);
        support::load_plugin(window, cx, FIXTURE_ID);
        assert!(support::plugin_is_on(window, FIXTURE_ID));
        assert!(window.find("proofread-plugin-slot").visible());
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
        support::open_plugin_page(window, cx, NETWORK);
        let requests = says(window, "requests", NETWORK);
        for expected in [
            "Connect to api.example.com",
            "Read files in its own folder, under assets",
            "Run git",
            "Read the variable PROOFREAD_FIXTURE_TOKEN",
            "Read the clipboard",
            "Quit Proofread",
        ] {
            assert!(
                requests.contains(expected),
                "the page must show `{expected}`; it showed: {requests}"
            );
        }
        window.click(format!("proofread-plugin-deny/{NETWORK}"), cx);
        window.render_frame(cx);
        assert_eq!(
            says(window, "state", NETWORK),
            "Not approved. None of its code has run."
        );
        assert!(window.try_find("proofread-plugin-slot").is_none());
    })
    .unwrap();
}

/// Split mode renders a line once per side, so a source line can have more
/// than one registration.
fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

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
    /// A source line added by the sample's second commit: unique in the sample.
    const CHANGED_LINE: &str =
        "use gpui_kit::{App, Application, QuitMode, TitlebarOptions, WindowOptions};";

    let fixtures = Fixtures::new(&["comparison-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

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
            support::find_all_by_name(window, CHANGED_LINE)
                .iter()
                .map(|element| (element.bounds(), element.visible()))
                .collect::<Vec<_>>()
                .len()
        );
        assert!(
            visible_label(window, CHANGED_LINE),
            "the selected comparison's split source is rendered"
        );

        support::approve_plugin(window, cx, FIXTURE_ID);
        window.render_frame(cx);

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
            window.try_find("proofread-settings-pages").is_none(),
            "the settings are closed"
        );

        assert!(window.try_find("dialog").is_none());
        assert_eq!(
            support::command_label(window, cx, "sample", "open-sample").as_deref(),
            Some("Open sample review · Unavailable: The sample review is already open.")
        );
        assert_eq!(
            support::command_label(window, cx, "plugins", "plugins").as_deref(),
            Some("Plugins…")
        );

        support::turn_off_from_band(window, cx, FIXTURE_ID, support::Asked::No);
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

    assert_minimum_coexistence(cx, handle, FIRST_FILE_LINE);

    let zoomed_minimum = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(zoomed_minimum.width, gpui_kit::px(1040.));
    assert_eq!(zoomed_minimum.height, gpui_kit::px(660.));
    assert_minimum_coexistence(cx, handle, FIRST_FILE_LINE);
}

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

fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::approve_plugin(window, cx, FIXTURE_ID);
    window.render_frame(cx);
    // The Diff records its viewport on a paint and lays its rows out again;
    // give the uncovered comparison its frames back.
    window.render_frame(cx);
}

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
        assert!(window.find("proofread-main-area").visible());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window.find("proofread-row-lists").visible(),
            "the way to the files stays usable"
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
        assert!(
            comparison.bounds().size.height * 2. >= detail.bounds().size.height - gpui_kit::px(5.),
            "the comparison keeps half the pane's body: {:?} of {:?}",
            comparison.bounds().size.height,
            detail.bounds().size.height
        );
    })
    .expect("render the minimum-size Proofread window");
}
