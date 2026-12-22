use crate::support;
use crate::support::plugins::{card_of, settle_until, wait_for_card};
use proofread_ui_repositories::identity as history_identity;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{fs, process};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

const FIXTURE_ID: &str = "dev.proofread.fixture.comparison";

/// The sample commit whose comparison carries a text file first and the
/// structured record second.
const MIXED_COMMIT: usize = 5;

/// The sample commit whose comparison carries only the structured record.
const RECORD_COMMIT: usize = 6;
const RECORD: &str = proofread_sample::REVIEW_RECORD_PATH;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Fixtures {
    base: PathBuf,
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

    fn rewrite(&self, change: impl FnOnce(&str) -> String) {
        let path = self.entry();
        let source = fs::read_to_string(&path).expect("read the fixture entry");
        fs::write(&path, change(&source)).expect("rewrite the fixture entry");
    }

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
    support::open_app(cx, support::Entry::Sources(fixtures.sources()))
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

fn open_commit(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, index: usize) {
    let id = proofread_sample::SampleReview::new().commits()[index]
        .comparison()
        .id()
        .clone();
    window.click(history_identity::commit_row(&id), cx);
    render(window, cx);
}

fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::approve_plugin(window, cx, FIXTURE_ID);
    settle(window, cx);
}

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
    fixtures.rewrite(|source| {
        let source = source.replace(
            "import { View, div } from \"gpui-kit\";",
            "import { View, div } from \"gpui-kit\";\n\
             import { connect } from \"net\";\n\
             import { readFile } from \"fs/promises\";",
        );
        source.replace(
            "function forgeReviews() {\n",
            "function forgeReviews() {\n\
             const denials = [];\n\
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
             throw new Error(denials.join(\" | \"));\n",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);
        let message = alert_label(window, "proofread-forge-error");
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

        support::open_plugin_page(window, cx, FIXTURE_ID);
        assert_eq!(
            support::plugin_page_says(window, "requests", FIXTURE_ID).as_deref(),
            Some("Keep saved data of its own"),
            "the grant did not widen"
        );
        support::close_settings(window, cx);
        render(window, cx);

        support::run_command(window, cx, "Open sample review");
        render(window, cx);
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
        assert!(host.forge_reviews().is_none());
        let entry = &host.entries()[0];
        let requests = entry.requests().expect("its requests");
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(entry.words_of(&requests[0]), "Keep saved data of its own");
    });
}

/// The fixture's `review-12/v1` file entry the large-artifact tests add to.
const FORGE_RECORD_ENTRY: &str = "            file(\n              \"fixtures/forge.record\",\n              recordSide(RECORD_V1),\n              recordSide(RECORD_V2),\n            ),";

const DOC_V1: &str = "# Fixture forge review\n\n- Supplied by the plugin's forge provider.\n";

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
    })
    .unwrap();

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
fn a_sixty_four_kilobyte_artifact_round_trips_between_the_provider_and_the_viewer(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    let note = LARGE_NOTE_BYTES;
    fixtures.rewrite(|source| {
        with_extra_file(
            source,
            "fixtures/large.record",
            &format!("recordSide([['note', 'x'.repeat({note})]])"),
            &format!("recordSide([['note', 'y'.repeat({note})]])"),
        )
    });
    let (handle, _view) = open(cx, &fixtures);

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
        support::next_file(window, cx);
        render(window, cx);
        support::next_file(window, cx);
        render(window, cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3"),
            "the large artifact is the selected file"
        );
    })
    .unwrap();
    let path = "fixtures/large.record";
    wait_for_card(cx, handle, path, "Fixture records: 1 changed fields");
    cx.update_window(handle, |_, window, _| {
        let digests = format!(
            "original {} \u{b7} modified {}",
            fnv1a_hex(&large_record(b'x')),
            fnv1a_hex(&large_record(b'y'))
        );
        assert!(
            !window.find_all_by_label(digests.as_str()).is_empty(),
            "the digests cover the whole artifact"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_artifact_over_the_side_bound_is_refused_without_truncation(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new();
    // Two fields of forty kilobytes: one side past the per-side bound.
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
    settle_until(cx, handle, |window| card_of(window, RECORD).is_some());

    cx.update_window(handle, |_, window, cx| {
        // The record of another commit is read for its viewer, and the plugin
        // is unloaded before that has come anywhere.
        open_commit(window, cx, MIXED_COMMIT);
        support::turn_off_from_band(window, cx, FIXTURE_ID, support::Asked::No);
        render(window, cx);

        assert!(window.try_find("proofread-plugin-slot").is_none());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();

    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        assert!(
            window.try_find("proofread-plugin-slot").is_none(),
            "no plugin view returns once its owner is unloaded"
        );
        assert_eq!(card_of(window, RECORD), None, "nor does its card");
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
        assert!(host.file_viewers().is_empty());
        assert!(host.forge_providers().is_empty());
        assert!(!host.grouping_state().is_available());
    });
}

#[gpui_kit::test]
fn an_answer_that_outlives_the_frame_budget_is_stopped_and_the_workspace_recovers(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new();
    fixtures.rewrite(|source| {
        source.replace(
            "function forgeReviews() {\n",
            "function forgeReviews() {\n  for (;;) {}\n",
        )
    });
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        let started = Instant::now();
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(20),
            "the runtime stopped the call instead of hanging the window ({elapsed:?})"
        );
        let message = alert_label(window, "proofread-forge-error");
        assert!(
            message.contains("ran for 2 s") && message.contains("was stopped"),
            "the runtime's own deadline report reaches the reviewer: {message}"
        );
        assert!(window.find("proofread-list-column").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.forge_reviews().is_none());
        assert!(
            host.loaded().is_some(),
            "a stopped computation is a failure, not an unload"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Open sample review");
        render(window, cx);
        support::turn_off_from_band(window, cx, FIXTURE_ID, support::Asked::No);
        render(window, cx);
        fixtures.restore();
        approve_fixture(window, cx);
        support::run_command(window, cx, "Source: Fixture forge");
        settle(window, cx);
        assert!(window.try_find("proofread-forge-error").is_none());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(
            host.forge_reviews().is_some(),
            "the reloaded plugin's answer is accepted"
        );
    });
}
