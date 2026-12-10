//! UI integration tests: the plugin lifecycle the feasibility gate depends on.
//!
//! One approved fixture runs in the production workspace, and these scenarios
//! observe what happens when its work does not finish, when its code asks for
//! authority it was never granted, and when the plugin is unloaded while work
//! it started is still pending. Everything happens through the surfaces the
//! application ships — the plugin sheet, the comparison-tool selector, the
//! review navigation, the unload command — against a plugin separately
//! supplied from the repository's fixture directory.

use crate::support;
use proofread_ui_repositories::identity as history_identity;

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
    support::run_command(window, cx, "Open sample review");
    render(window, cx);
}

/// Wait, within a bound, for the plugin's computed summary to be drawn.
///
/// The plugin computes inside the frame that materializes its surface, under the
/// runtime's own fixed 2 s budget, so the outcome is a production fact rather
/// than a test timing. What this helper removes is the assumption that the
/// result appears within a fixed number of frames: a loaded machine may need
/// more frames to reach the same outcome, and waiting for the outcome keeps the
/// assertion about the result the one under test.
/// What the plugin request produced, observed at the production outcome.
enum PluginOutcome {
    /// The host drew the plugin's computed summary.
    Summary(String),
    /// The host reported a failure (for example the runtime's own deadline).
    Failed(String),
}

/// The runtime's own per-item budget message, as the host reports it.
///
/// The preserved failure from this suite was:
/// "The comparison tool failed: A list item ran for 2 s without returning and was
/// stopped." followed by the plugin's stack. `PluginComparisonError` carries only
/// this message, so the runtime's sentence is what identifies a budget stop;
/// every other failure is a different fact and must be reported as one.
const RUNTIME_BUDGET_SENTENCE: &str = "A list item ran for 2 s without returning and was stopped";

/// Whether a reported failure is the runtime stopping an item at its budget.
fn is_runtime_budget_stop(message: &str) -> bool {
    message.contains(RUNTIME_BUDGET_SENTENCE)
}

/// Wait, within a bound, for the plugin request to reach an outcome.
///
/// The plugin computes inside the frame that materializes its surface. The
/// runtime stops any item that runs longer than its budget — 2 s for the
/// approved fixture proof — so a loaded machine can produce that outcome instead
/// of a summary. Waiting stops as soon as either outcome exists, so a failed
/// request is reported at once instead of spinning frames that compete with the
/// other tests in this binary.
fn wait_for_plugin_outcome(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    view: &gpui_kit::Entity<proofread::Proofread>,
) -> Option<PluginOutcome> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        window.render_frame(cx);
        if let Some(element) = window.try_find("proofread-plugin-comparison-summary") {
            return Some(PluginOutcome::Summary(
                element.label().unwrap_or_default().to_string(),
            ));
        }
        if let Some(error) = view.read(cx).extensions().read(cx).comparison_error() {
            return Some(PluginOutcome::Failed(error.message().to_owned()));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}

/// A budget stop is the only failure this test retries.
#[test]
fn only_the_runtimes_budget_message_is_treated_as_retryable() {
    let preserved = "The comparison tool failed: A list item ran for 2 s without returning and was stopped.\nCheck for a loop that never ends; prepare item data ahead of time so rendering one item stays cheap.\n    at digest (main.js:310:1)";
    assert!(
        is_runtime_budget_stop(preserved),
        "the preserved failure is recognised as the runtime's budget"
    );
    for other in [
        "The comparison tool failed: the result does not match the contract.",
        "The comparison is no longer current; the request was refused.",
        "the original side is 70000 bytes; this boundary carries at most 65536 bytes per side.",
        "The plugin session ended before the result arrived.",
        "",
    ] {
        assert!(
            !is_runtime_budget_stop(other),
            "only a budget stop may be retried, not: {other}"
        );
    }
}

/// Select one sample commit through its production history row.
fn open_commit(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, index: usize) {
    let id = proofread_sample::SampleReview::new().commits()[index]
        .comparison()
        .id()
        .clone();
    window.click(history_identity::commit_row(&id), cx);
    render(window, cx);
}

/// Approve the fixture once through the production plugin sheet.
fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Plugins");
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

/// A history row for one comparison identity.
fn commit_row(id: &str) -> gpui_kit::ElementId {
    history_identity::commit_row(&proofread_review::ComparisonId::new(id))
}

/// The fixture's own `PRR1` record format, written here independently of the
/// plugin so the digests and lengths it asserts have an outside source.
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

/// FNV-1a over bytes, the digest the fixture documents.
fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// The value length that makes one `note` field fill a side exactly to the
/// contract's bound: seven header bytes, one key-length byte, a four-byte key
/// and a two-byte value length leave this much for the value.
const LARGE_NOTE_BYTES: usize = proofread_comparison::MAX_ARTIFACT_SIDE_BYTES - 14;

/// A `PRR1` record of exactly one side bound's worth of bytes.
fn large_record(fill: u8) -> Vec<u8> {
    let note = String::from_utf8(vec![fill; LARGE_NOTE_BYTES]).expect("ascii");
    record(&[("note", note.as_str())])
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
            "  const before = content(",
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
             const before = content(",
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
        support::run_command(window, cx, "Plugins");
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
        assert!(window.find("proofread-list-column").visible());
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

/// The fixture's `review-12/v1` file entry the large-artifact tests add to.
const FORGE_RECORD_ENTRY: &str = "            file(\n              \"fixtures/forge.record\",\n              recordSide(RECORD_V1),\n              recordSide(RECORD_V2),\n            ),";

const DOC_V1: &str = "# Fixture forge review\n\n- Supplied by the plugin's forge provider.\n";

/// Add one more file to the fixture's `review-12/v1` comparison.
fn with_extra_file(source: &str, name: &str, original: &str, modified: &str) -> String {
    let extra =
        format!("{FORGE_RECORD_ENTRY}\n            file({name:?}, {original}, {modified}),");
    assert!(
        source.contains(FORGE_RECORD_ENTRY),
        "the fixture's forge record entry must be where this test expects it"
    );
    source.replace(FORGE_RECORD_ENTRY, &extra)
}

#[gpui_kit::test]
fn review_content_of_several_kilobytes_crosses_the_boundary_byte_for_byte(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    // Four kilobytes on one side: far past what one plain number per byte could
    // carry before the content encoding changed, and well inside the side bound.
    fixtures.rewrite(|source| {
        source.replace("textSide(DOC_V1)", "textSide(DOC_V1 + \"x\".repeat(4000))")
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);

        if let Some(error) = window.try_find("proofread-forge-error") {
            panic!(
                "a few kilobytes of content is inside the contract: {:?}",
                error.label()
            );
        }
        // The built-in text route presents the supplied document, so this is a
        // usable review and not just a stored answer.
        window.click(
            commit_row("forge/fixture-forge/comparison/review-12/v1"),
            cx,
        );
        render(window, cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2"),
            "the supplied comparison is presented with both of its files"
        );
        assert!(window.find("proofread-next-change").visible());
    })
    .unwrap();

    // The bytes the host kept are exactly the bytes the provider encoded.
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let reviews = host.forge_reviews().expect("the supplied reviews");
        let comparison = reviews
            .comparison(&proofread_review::ComparisonId::new(
                "forge/fixture-forge/comparison/review-12/v1",
            ))
            .expect("the first comparison");
        let file = comparison
            .files()
            .iter()
            .find(|file| file.path() == "docs/forge.md")
            .expect("the supplied document");
        let side = |side: &proofread_review::FileSide| {
            side.version()
                .expect("both sides exist")
                .content()
                .bytes()
                .to_vec()
        };
        let expected = format!("{DOC_V1}{}", "x".repeat(4000));
        assert_eq!(String::from_utf8(side(file.original())).unwrap(), expected);
        assert_eq!(
            String::from_utf8(side(file.modified())).unwrap(),
            DOC_V2_LITERAL
        );
    });
}

/// The fixture's unchanged second document, written out here so the assertion
/// has an outside source of truth.
const DOC_V2_LITERAL: &str = "# Fixture forge review\n\n- Supplied by the plugin's forge provider.\n- The plugin computed this review data.\n";

#[gpui_kit::test]
fn a_sixty_four_kilobyte_artifact_round_trips_between_the_provider_and_the_tool(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    // One side of exactly the contract's per-side bound, supplied by the
    // provider and then carried back to the tool as the selected artifact.
    let note = LARGE_NOTE_BYTES;
    fixtures.rewrite(|source| {
        with_extra_file(
            source,
            "fixtures/large.record",
            &format!("recordSide([['note', 'x'.repeat({note})]])"),
            &format!("recordSide([['note', 'y'.repeat({note})]])"),
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);
        assert!(window.try_find("proofread-forge-error").is_none());

        // The large file is the third file of the first comparison.
        window.click(
            commit_row("forge/fixture-forge/comparison/review-12/v1"),
            cx,
        );
        render(window, cx);
        window.click("proofread-next-file", cx);
        render(window, cx);
        window.click("proofread-next-file", cx);
        render(window, cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3"),
            "the large artifact is the selected file"
        );
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        select_tool(window, cx);
        // At most one retry, and only when the runtime reports that it stopped
        // the item at its 2 s budget: the fixture computation is deterministic
        // and cheap, and a machine busy with the rest of this binary can starve
        // one item past that budget. Any other failure — a malformed result, a
        // stale generation, a refused artifact — and a missing outcome fail
        // immediately, so this retry cannot hide an ordinary regression. The
        // assertions below still require the exact computed digests.
        let mut outcome = wait_for_plugin_outcome(window, cx, &view);
        let budget_stop = matches!(
            &outcome,
            Some(PluginOutcome::Failed(message)) if is_runtime_budget_stop(message)
        );
        if budget_stop {
            select_tool(window, cx);
            outcome = wait_for_plugin_outcome(window, cx, &view);
        }
        let summary = match outcome {
            Some(PluginOutcome::Summary(summary)) => summary,
            Some(PluginOutcome::Failed(message)) => {
                panic!("the plugin must compute on the 64 KiB artifact; host reported: {message}")
            }
            None => panic!(
                "the plugin must compute on the 64 KiB artifact; host says {:?}",
                view.read(cx).extensions().read(cx).comparison_error()
            ),
        };
        assert!(
            summary.contains("fixtures/large.record") && summary.contains("1 changed fields"),
            "the plugin parsed the artifact it was given: {summary}"
        );
        let digests = window
            .find("proofread-plugin-comparison-digests")
            .label()
            .expect("the plugin's digests")
            .to_string();
        // The digest of 65536 bytes can only be right if every byte arrived.
        assert_eq!(
            digests,
            format!(
                "original {} \u{b7} modified {}",
                fnv1a_hex(&large_record(b'x')),
                fnv1a_hex(&large_record(b'y'))
            ),
            "the plugin's digest covers the whole artifact"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let result = host.comparison_result().expect("the computed result");
        assert_eq!(result.path(), "fixtures/large.record");
        assert_eq!(result.original_digest(), fnv1a_hex(&large_record(b'x')));
        assert_eq!(result.modified_digest(), fnv1a_hex(&large_record(b'y')));
        let rows = result.rows();
        assert_eq!(rows.len(), 1, "one changed field");
        assert!(
            rows[0].text().starts_with("note: xxx"),
            "{}",
            rows[0].text()
        );
        assert!(rows[0].is_changed());
    });
}

#[gpui_kit::test]
fn an_artifact_over_the_side_bound_is_refused_without_truncation(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    // Two fields of forty kilobytes: one side past the per-side bound. The
    // answer is refused, never truncated to fit.
    fixtures.rewrite(|source| {
        with_extra_file(
            source,
            "fixtures/large.record",
            "recordSide([['note', 'x'.repeat(40000)], ['other', 'x'.repeat(40000)]])",
            "recordSide([['note', 'y'.repeat(40000)], ['other', 'y'.repeat(40000)]])",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);

        let message = alert_label(window, "proofread-forge-error");
        assert!(
            message.contains("at most") && message.contains("bytes per side"),
            "the refusal names the side bound: {message}"
        );

        // The failure belongs to the source: the built-in review still works.
        support::run_command(window, cx, "Open sample review");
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
        assert!(
            host.forge_reviews().is_none(),
            "no truncated answer is kept"
        );
        assert!(host.forge_error().is_some());
        assert!(host.loaded().is_some(), "the provider is still loaded");
    });
}

#[gpui_kit::test]
fn a_side_that_is_not_canonical_base64_is_refused_with_the_encoding_named(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    fixtures.rewrite(|source| {
        with_extra_file(
            source,
            "fixtures/large.record",
            "({ media: MEDIA, schema: SCHEMA, encoding: 'base64', bytes: 'not base64!' })",
            "recordSide([['note', 'y']])",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);

        let message = alert_label(window, "proofread-forge-error");
        assert!(
            message.contains("base64"),
            "the refusal names the content encoding: {message}"
        );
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
fn a_comparison_with_no_artifact_is_not_presented_as_pending_work(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);

        // A real plugin result on a real artifact first, so the empty
        // comparison below has something obsolete to invalidate.
        window.click(
            commit_row("forge/fixture-forge/comparison/review-12/v1"),
            cx,
        );
        render(window, cx);
        window.click("proofread-next-file", cx);
        render(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        select_tool(window, cx);
        assert!(window.find("proofread-plugin-comparison").visible());
    })
    .unwrap();

    // The supplied empty comparison has no file at all: the tool stays
    // selected, nothing is prepared, and no old result may answer it.
    cx.update_window(handle, |_, window, cx| {
        window.click(
            commit_row("forge/fixture-forge/comparison/review-13/empty"),
            cx,
        );
        settle(window, cx);

        assert!(
            window.try_find("proofread-plugin-comparison").is_none(),
            "the previous comparison's result does not answer the empty one"
        );
        assert!(
            window
                .try_find("proofread-plugin-comparison-pending")
                .is_none(),
            "nothing is preparing, so the region must not claim it is"
        );
        let message = window.find("proofread-plugin-comparison-unavailable");
        assert!(message.visible());
        assert!(
            message
                .label()
                .unwrap_or_default()
                .contains("no artifact for the selected tool"),
            "{:?}",
            message.label()
        );
        // The detail region and the rest of the workspace stay usable, and the
        // built-in tool is one palette command away (an empty comparison has no
        // diff bar to choose it in).
        assert!(window.find("proofread-list-column").visible());
        support::run_command(window, cx, "Show as: Text");
        render(window, cx);
        assert!(
            window
                .try_find("proofread-plugin-comparison-unavailable")
                .is_none(),
            "the built-in tool does not claim a plugin artifact either"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.comparison_result().is_none());
        assert!(host.comparison_error().is_none());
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
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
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
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "only the built-in tool is left, so there is nothing to choose"
        );
        // The built-in comparison still presents the comparison the workspace
        // moved to, so the unload left the review usable rather than empty.
        let selected = proofread_sample::SampleReview::new().commits()[MIXED_COMMIT]
            .comparison()
            .id()
            .clone();
        assert_eq!(
            window
                .find(history_identity::commit_row(&selected))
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
            "  const before = content(",
            "  for (;;) {}\n  const before = content(",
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
        assert!(window.find("proofread-list-column").visible());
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
        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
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
