//! UI integration tests: the plugin lifecycle the feasibility gate depends on.
//!
//! One approved fixture runs in the production workspace, and these scenarios
//! observe what happens when its work does not finish, when its code asks for
//! authority it was never granted, and when the plugin is unloaded while work
//! it started is still pending. Everything happens through the surfaces the
//! application ships — the plugin sheet, the comparison-tool selector, the
//! review navigation, the unload command — against a plugin separately
//! supplied from the repository's fixture directory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{fs, process};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";
const CONTRIBUTION: &str = "artifact-diff";

/// The sample commit whose comparison carries a text file first and the
/// structured record second.
const MIXED_COMMIT: usize = 5;

/// The sample commit whose comparison carries only the structured record.
const RECORD_COMMIT: usize = 6;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with a copy of the repository's fixture.
struct Fixtures {
    base: PathBuf,
    /// The fixture's entry as it was supplied, so a test can put back what it
    /// rewrote.
    original: String,
}

impl Fixtures {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-lifecycle-{}-{}",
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
        let original = fs::read_to_string(base.join("plugins/comparison-plugin/main.js"))
            .expect("read the supplied fixture entry");
        Self { base, original }
    }

    fn sources(&self) -> ExtensionSources {
        ExtensionSources::at(self.base.join("plugins"), self.base.join("data"))
    }

    fn entry(&self) -> PathBuf {
        self.base.join("plugins/comparison-plugin/main.js")
    }

    /// Rewrite the separately supplied plugin source, as a plugin author does
    /// between two loads of the same host binary.
    fn rewrite(&self, change: impl FnOnce(&str) -> String) {
        let path = self.entry();
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(&path, change(&source)).expect("rewrite the fixture entry");
    }

    /// Put the supplied fixture entry back.
    fn restore(&self) {
        fs::write(self.entry(), &self.original).expect("restore the fixture entry");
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

fn settle(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    for _ in 0..4 {
        window.render_frame(cx);
    }
}

fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-open-sample", cx);
    render(window, cx);
}

/// Select one sample commit through its production history row.
fn open_commit(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, index: usize) {
    let id = proofread_sample::SampleReview::new().commits()[index]
        .comparison()
        .id()
        .clone();
    window.click(proofread::identity::commit_row(&id), cx);
    render(window, cx);
}

/// Approve the fixture once through the production plugin sheet.
fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-plugins", cx);
    window.render_frame(cx);
    window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
    window.render_frame(cx);
    window.click("plugins-close", cx);
    settle(window, cx);
}

fn select_tool(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click(format!("proofread-comparison-tool/{CONTRIBUTION}"), cx);
    render(window, cx);
}

fn alert_label(window: &gpui_kit::Window, id: &'static str) -> String {
    let element = window.find(id);
    assert_eq!(element.role(), Some(Role::Alert), "{id} is an alert");
    assert!(element.visible(), "{id} is visible");
    element.label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn attempting_ungranted_authority_is_denied_and_the_approved_grant_is_unchanged(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    // The supplied fixture asks for its own storage and nothing else. This
    // variant of its code attempts the authority classes its manifest never
    // requested, through the runtime's own supported modules (`fetch`, `net`,
    // `fs/promises`, `process`), and reports what each returned. Nothing here is
    // a host stub: every refusal is the runtime's.
    fixtures.rewrite(|source| {
        let source = source.replace(
            "import { View, div } from \"gpui-kit\";",
            "import { View, div } from \"gpui-kit\";\n\
             import { connect } from \"net\";\n\
             import { readFile } from \"fs/promises\";",
        );
        source.replace(
            "  const before = parseRecord(",
            "  const denials = [];\n\
             const attempt = (what, run) => {\n\
               try {\n\
                 run();\n\
                 denials.push(`${what}: allowed`);\n\
               } catch (error) {\n\
                 denials.push(`${what}: ${error.message}`);\n\
               }\n\
             };\n\
             attempt(\"network\", () => fetch(\"https://api.example.com/probe\"));\n\
             attempt(\"socket\", () => connect(\"api.example.com\", 443));\n\
             attempt(\"repository\", () => readFile(\"/home/proofread/repository/.git/config\"));\n\
             attempt(\"subprocess\", () => process.run(\"git\", [\"status\"]));\n\
             attempt(\"exit\", () => process.exit(1));\n\
             throw new Error(denials.join(\" | \"));\n\
             const before = parseRecord(",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        select_tool(window, cx);
        let message = alert_label(window, "proofread-plugin-comparison-error");
        for expected in [
            "network: HTTP request GET https://api.example.com/probe is not granted",
            "socket: network access to `api.example.com` is not granted",
            "repository: filesystem read is not granted; declare capabilities.fs.read in the manifest",
            "subprocess: running `git` is not granted; add it to capabilities.fs.execute",
            "exit: process.exit() is not granted; set capabilities.process.exit to true",
        ] {
            assert!(
                message.contains(expected),
                "the runtime denied {expected:?}: {message}"
            );
        }
        assert!(
            !message.contains("allowed"),
            "no ungranted authority was silently permitted: {message}"
        );

        // The grant the user approved is the one still in force: the sheet
        // lists the plugin's own storage and nothing more, after the denials.
        window.click("proofread-plugins", cx);
        window.render_frame(cx);
        let requests = window
            .find(format!("plugin-requests-{FIXTURE_ID}"))
            .label()
            .expect("the plugin's requested authority")
            .to_string();
        assert_eq!(requests, "storage: its own", "the grant did not widen");
        window.click("plugins-close", cx);
        render(window, cx);

        // The workspace recovers without unloading: the built-in route is one
        // click away and drops the plugin failure.
        window.click("proofread-comparison-tool-text", cx);
        render(window, cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "the built-in tool clears the denied-capability failure"
        );
        assert!(window.find("proofread-history-pane").visible());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(
            host.loaded().is_some(),
            "a denied capability is a plugin failure, not an unload"
        );
        assert!(host.comparison_result().is_none());
        let entry = &host.entries()[0];
        assert_eq!(entry.request_summary(), "storage: its own");
    });
}

#[gpui_kit::test]
fn a_review_set_beyond_the_runtime_return_envelope_is_refused_and_the_source_recovers(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    // The provider answers with one side of about four kilobytes. That is
    // inside the host contract's own per-side bound, but the runtime carries a
    // returned value as plain data and counts every array element, so the
    // answer crosses a smaller envelope than the contract states.
    fixtures.rewrite(|source| {
        source.replace("textSide(DOC_V1)", "textSide(DOC_V1 + \"x\".repeat(4000))")
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        window.click("proofread-source-forge/fixture-forge", cx);
        settle(window, cx);

        let message = alert_label(window, "proofread-forge-error");
        assert!(
            message.contains("too many values"),
            "the runtime's own envelope is named: {message}"
        );

        // The failure is the source's, not the workspace's: the rest of the
        // window still works and the built-in source is one click away.
        window.click("proofread-open-sample", cx);
        render(window, cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some(proofread_sample::SAMPLE_SOURCE_TITLE)
        );
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.forge_reviews().is_none());
        assert!(host.forge_error().is_some());
        assert!(host.loaded().is_some(), "the provider is still loaded");
    });
}

#[gpui_kit::test]
fn work_that_began_before_the_unload_cannot_resurrect_plugin_data(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        select_tool(window, cx);
        assert!(window.find("proofread-plugin-comparison").visible());

        // Selecting another comparison invalidates that result and starts a
        // fresh host preparation of the new artifact. The plugin is unloaded
        // before that preparation is advanced at all.
        open_commit(window, cx, MIXED_COMMIT);
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the previous comparison's result does not answer the new one"
        );
        window.click("proofread-plugin-unload", cx);
        render(window, cx);

        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            view.read(cx)
                .extensions()
                .read(cx)
                .comparison_result()
                .is_none(),
            "the unloaded plugin has no result, not even a pending one"
        );
    })
    .unwrap();

    // The preparation the host started before the unload completes on its own.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "no plugin view returns once its owner is unloaded"
        );
        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "a completed preparation cannot resurrect a plugin result"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{CONTRIBUTION}"))
                .is_none(),
            "the contribution stays gone"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true)
        );
        // The built-in comparison still presents the comparison the workspace
        // moved to, so the unload left the review usable rather than empty.
        let selected = proofread_sample::SampleReview::new().commits()[MIXED_COMMIT]
            .comparison()
            .id()
            .clone();
        assert_eq!(
            window
                .find(proofread::identity::commit_row(&selected))
                .selected(),
            Some(true)
        );
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.loaded().is_none());
        assert!(host.comparison_tools().is_empty());
        assert!(host.comparison_result().is_none());
        assert!(host.comparison_error().is_none());
        assert!(host.forge_providers().is_empty());
        assert!(!host.grouping_state().is_available());
    });
}

#[gpui_kit::test]
fn a_computation_that_outlives_the_frame_budget_is_stopped_and_the_workspace_recovers(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    // The plugin's own computation, in the separately supplied copy, never
    // returns. The runtime's frame budget is the only thing that can stop it.
    fixtures.rewrite(|source| {
        source.replace(
            "  const before = parseRecord(",
            "  for (;;) {}\n  const before = parseRecord(",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        open_commit(window, cx, RECORD_COMMIT);
        approve_fixture(window, cx);
    })
    .unwrap();
    // The comparison's artifact is prepared on a background task; the request
    // exists only once that preparation lands.
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        let started = Instant::now();
        select_tool(window, cx);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(20),
            "the runtime stopped the call instead of hanging the window ({elapsed:?})"
        );

        let message = alert_label(window, "proofread-plugin-comparison-error");
        assert!(
            message.contains("ran for 2 s") && message.contains("was stopped"),
            "the runtime's own deadline report reaches the region: {message}"
        );

        // The rest of the workspace is untouched: the detail region still
        // shows the comparison, history is still listed, and the built-in
        // route is selectable without unloading anything.
        assert!(window.find("proofread-history-pane").visible());
        assert!(window.find("proofread-file-indicator").visible());
        window.click("proofread-comparison-tool-text", cx);
        render(window, cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-error")
                .is_none(),
            "choosing the built-in tool clears the plugin failure"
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
        assert!(
            host.loaded().is_some(),
            "a stopped computation is a failure, not an unload"
        );
    });

    // The runtime itself survived being cut off: the supplied fixture, put
    // back and loaded again on this host, computes its result again.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-plugin-unload", cx);
        render(window, cx);
        fixtures.restore();
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        select_tool(window, cx);
        render(window, cx);
        let summary = window
            .find("proofread-plugin-comparison-summary")
            .label()
            .expect("the recomputed summary")
            .to_string();
        assert!(
            summary.contains("revision 1") && summary.contains("changed fields"),
            "the plugin computes again after the interrupt: {summary}"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(
            host.comparison_result().is_some(),
            "the reloaded plugin's result is accepted"
        );
        assert!(host.comparison_error().is_none());
    });
}
