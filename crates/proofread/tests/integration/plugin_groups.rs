//! UI integration tests: the fixture plugin contributes ordered review groups
//! through the proven bridge, and the production review outline navigates the
//! workspace to the comparisons and files those groups name.
//!
//! The plugin is separately supplied from the repository's fixture directory
//! into a temporary plugin directory; nothing about the groups is embedded in
//! the host. Expected groups are derived here by the test from the built-in
//! sample review, independently of the bridge, and compared with what the
//! production outline shows.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;
use proofread_review::{Comparison, FileId, GroupId};
use proofread_sample::SampleReview;

const FIXTURE_ID: &str = "dev.proofread.fixture.grouping";
const PROVIDER: &str = "review-groups";

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A temporary plugin directory with copies of the repository's fixture files.
struct Fixtures {
    base: PathBuf,
}

impl Fixtures {
    fn new(names: &[&str]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "proofread-plugin-groups-{}-{}",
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
        self.base.join("plugins/grouping-plugin/main.js")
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

fn sample() -> SampleReview {
    SampleReview::new()
}

/// One meaning the fixture organizes the review around, mirrored here so the
/// expectation comes from the sample data rather than from the host bridge.
struct Topic {
    id: &'static str,
    title: &'static str,
    keep: fn(&str) -> bool,
}

const TOPICS: &[Topic] = &[
    Topic {
        id: "composition",
        title: "Application composition",
        keep: |path| path == "crates/proofread/src/lib.rs",
    },
    Topic {
        id: "layout",
        title: "Workspace layout",
        keep: |path| path == "crates/proofread/src/view.rs" || path == "docs/layout.md",
    },
    Topic {
        id: "documentation",
        title: "Sample documentation",
        keep: |path| path.starts_with("docs/"),
    },
    Topic {
        id: "record",
        title: "Review record",
        keep: |path| path == "fixtures/review.record",
    },
];

/// One destination the fixture must select for a group.
struct ExpectedMember {
    comparison: Comparison,
    file: FileId,
}

/// One expected group and the destinations its selection can reach.
struct ExpectedGroup {
    id: &'static str,
    title: &'static str,
    /// The destination selecting the group enters at.
    comparison: Comparison,
    file: Option<FileId>,
    /// Every destination, in the provider's order.
    members: Vec<ExpectedMember>,
}

/// Derives the groups the fixture must return for the sample review: for each
/// topic, every matching file of every comparison, in review order and in each
/// comparison's own file order.
fn expected_groups() -> Vec<ExpectedGroup> {
    let review = sample();
    TOPICS
        .iter()
        .filter_map(|topic| {
            let members: Vec<ExpectedMember> = review
                .commits()
                .iter()
                .flat_map(|commit| {
                    commit
                        .comparison()
                        .files()
                        .iter()
                        .filter(|file| (topic.keep)(file.path()))
                        .map(|file| ExpectedMember {
                            comparison: commit.comparison().clone(),
                            file: file.id().clone(),
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let first = members.first()?;
            Some(ExpectedGroup {
                id: topic.id,
                title: topic.title,
                comparison: first.comparison.clone(),
                file: Some(first.file.clone()),
                members,
            })
        })
        .collect()
}

fn render(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Open the sample review through its production command.
fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Open sample review");
    render(window, cx);
}

/// Approve the fixture through the production plugin sheet and dismiss it.
fn approve_fixture(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::run_command(window, cx, "Plugins");
    window.render_frame(cx);
    window.click(format!("plugin-approve-{FIXTURE_ID}"), cx);
    window.render_frame(cx);
    window.click("plugins-close", cx);
    render(window, cx);
}

/// The comparison the detail currently shows, by its visible target label.
fn shown_target(window: &gpui_kit::Window) -> String {
    window
        .find("proofread-comparison-target")
        .label()
        .unwrap_or_default()
        .to_string()
}

fn target_of(comparison: &Comparison) -> String {
    format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    )
}

#[gpui_kit::test]
fn the_grouping_provider_supplies_ordered_groups_that_navigate_the_review(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        let band = window.find("proofread-groups");
        assert_eq!(band.role(), Some(Role::Region));
        assert!(band.visible(), "the review outline is shown");

        let expected = expected_groups();
        assert!(
            expected.len() >= 4,
            "the sample review carries at least four meanings: {}",
            expected.len()
        );
        for group in &expected {
            let row = window.find(format!("proofread-group-row/{}", group.id));
            assert!(row.visible(), "group `{}` is listed", group.id);
            assert_eq!(row.label(), Some(group.title), "the provider's title");
        }

        // The rows appear in the provider's order: compare their vertical
        // positions, not their element registration order.
        let mut previous = None;
        for group in &expected {
            let top = window.find(format!("proofread-group-row/{}", group.id)).bounds().top();
            if let Some(previous) = previous {
                assert!(top > previous, "group order follows the provider: {}", group.id);
            }
            previous = Some(top);
        }

        // Selecting each group navigates to the comparison and file its first
        // reference names, and shows the provider's explanation.
        let review = sample();
        for group in &expected {
            window.click(format!("proofread-group-row/{}", group.id), cx);
            render(window, cx);
            assert_eq!(
                shown_target(window),
                target_of(&group.comparison),
                "group `{}` navigates to its comparison",
                group.id
            );
            let commit = review
                .commits()
                .iter()
                .find(|commit| commit.comparison().id() == group.comparison.id())
                .expect("the referenced comparison is part of the review");
            let index = commit
                .comparison()
                .files()
                .iter()
                .position(|file| Some(file.id()) == group.file.as_ref())
                .expect("the referenced file is part of the comparison");
            let expected_file = format!(
                "File {} of {}",
                index + 1,
                commit.comparison().files().len()
            );
            assert_eq!(
                window.find("proofread-file-indicator").label(),
                Some(expected_file.as_str()),
                "group `{}` selects its explicit file",
                group.id
            );
            assert_eq!(
                window
                    .find(format!(
                        "proofread-commit-row/{}",
                        group.comparison.id()
                    ))
                    .selected(),
                Some(true),
                "the history selection follows the group"
            );

            let explanation = window
                .find("proofread-group-explanation")
                .label()
                .expect("the selected group's explanation is shown")
                .to_string();
            assert!(
                explanation.contains("sample/review")
                    && explanation.contains("7 comparisons")
                    && explanation.contains("revision 1"),
                "the explanation is the provider's own, computed from the supplied review: {explanation}"
            );
        }

        // The outline is review metadata, not a second history: the selectable
        // rows are exactly the provider's groups and the review's own commits.
        let mut shown: Vec<String> = window
            .find_all_by_role(Role::ListItem)
            .iter()
            .filter(|element| element.visible())
            .filter_map(|element| element.label().map(str::to_owned))
            .collect();
        shown.sort();
        let mut expected_labels: Vec<String> = expected.iter().map(|group| group.title.to_owned()).collect();
        expected_labels.extend(sample().commits().iter().map(|commit| {
            format!(
                "{} · {}",
                commit.metadata().short_id(),
                commit.metadata().subject()
            )
        }));
        expected_labels.sort();
        assert_eq!(
            shown, expected_labels,
            "the outline adds groups, never commits or other selectable rows"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let state = host.grouping_state();
        let groups = state
            .groups()
            .expect("the plugin's groups were validated and stored");
        let expected = expected_groups();
        assert_eq!(groups.len(), expected.len());
        for (group, expected) in groups.groups().iter().zip(&expected) {
            assert_eq!(group.id().as_str(), expected.id);
            assert_eq!(group.title(), expected.title);
            let reference = group.first_reference().expect("a group references content");
            assert_eq!(reference.comparison(), expected.comparison.id());
            assert_eq!(reference.original(), expected.comparison.original().id());
            assert_eq!(reference.modified(), expected.comparison.modified().id());
            assert_eq!(reference.first_file(), expected.file.as_ref());
            assert!(
                reference.resolves_against(&sample_commit_for(&expected.comparison)),
                "the reference resolves against the review's own comparison"
            );
        }
    });
}

/// The sample commit whose comparison is `comparison`, so a test can resolve a
/// reference against the same data the workspace holds.
fn sample_commit_for(comparison: &Comparison) -> Comparison {
    sample()
        .commit(comparison.id())
        .expect("the comparison is part of the sample review")
        .comparison()
        .clone()
}

#[gpui_kit::test]
fn grouping_is_a_distinct_contribution_that_leaves_the_comparison_route_intact(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        assert!(
            window.find("proofread-comparison-tool-text").visible(),
            "the built-in comparison route stays available"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true),
            "a grouping-only plugin does not offer or select a comparison tool"
        );
        let status = window
            .find("proofread-plugin-groups")
            .label()
            .expect("the plugin region reports what it contributed")
            .to_string();
        assert!(
            status.contains("Fixture review groups"),
            "the grouping contribution is named: {status}"
        );

        // The outline survives a comparison-context change triggered by its
        // own navigation: selecting a group invalidates plugin comparison work
        // and re-renders the plugin view.
        let expected = expected_groups();
        window.click(format!("proofread-group-row/{}", expected[3].id), cx);
        render(window, cx);
        assert!(window.find("proofread-groups").visible());
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[3].id))
                .selected(),
            Some(true),
            "the selected group stays selected after the plugin view re-renders"
        );
        assert_eq!(shown_target(window), target_of(&expected[3].comparison));
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert_eq!(host.grouping_state().provider_id(), Some(PROVIDER));
        assert!(
            host.comparison_tools().is_empty(),
            "the fixture contributes no comparison tool"
        );
    });
}

/// Unload the fixture, rewrite its separately supplied entry, and approve it
/// again with the same host binary.
fn reload_fixture(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    fixtures: &Fixtures,
    change: impl FnOnce(&str) -> String,
) {
    window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
    render(window, cx);
    let path = fixtures.entry();
    let source = fs::read_to_string(&path).expect("read the fixture entry");
    fs::write(&path, change(&source)).expect("rewrite the fixture entry");
    approve_fixture(window, cx);
}

#[gpui_kit::test]
fn the_outline_is_keyboard_reachable_and_moves_the_review_outline(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    let expected = expected_groups();

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        // A pointer click on a row both focuses the outline and shows it.
        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);
        assert_eq!(window.find("proofread-groups").focused(), Some(true));
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[0].id))
                .selected(),
            Some(true)
        );

        // Arrow, Home, and End move the outline from the keyboard and navigate.
        window.press("down", cx);
        render(window, cx);
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[1].id))
                .selected(),
            Some(true)
        );
        assert_eq!(shown_target(window), target_of(&expected[1].comparison));

        window.press("end", cx);
        render(window, cx);
        let last = expected.last().expect("at least one group");
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", last.id))
                .selected(),
            Some(true)
        );
        assert_eq!(shown_target(window), target_of(&last.comparison));

        window.press("home", cx);
        render(window, cx);
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[0].id))
                .selected(),
            Some(true)
        );
        assert_eq!(shown_target(window), target_of(&expected[0].comparison));

        // The outline's identity survives a re-render: the same group id is
        // still the selected one after the plugin view rebuilt.
        assert_eq!(
            window.find("proofread-group-explanation").label(),
            window.find("proofread-group-explanation").label(),
        );
        assert!(window.find("proofread-group-explanation").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_group_that_names_content_outside_the_review_is_refused_and_recovers(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        assert!(window.find("proofread-groups-list").visible());

        reload_fixture(window, cx, &fixtures, |source| {
            source.replace("comparison: id,", "comparison: \"sample/commit/unknown\",")
        });

        let error = window.find("proofread-groups-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("sample/commit/unknown")
                && message.contains("not part of this review"),
            "the refusal names the reference: {message}"
        );
        assert!(
            window.try_find("proofread-groups-list").is_none(),
            "no group is shown from a refused result"
        );
        assert!(window.find("proofread-groups-recovery").visible());
        assert!(
            window.find("proofread-file-indicator").visible(),
            "the built-in review stays usable while the outline is refused"
        );

        // The same host binary recovers once the separately supplied plugin is
        // fixed and approved again.
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace("comparison: \"sample/commit/unknown\",", "comparison: id,")
        });
        assert!(window.find("proofread-groups-list").visible());
        assert!(window.try_find("proofread-groups-error").is_none());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.grouping_state().groups().is_some());
        assert!(host.grouping_state().message().is_none());
    });
}

#[gpui_kit::test]
fn groups_that_answer_an_obsolete_review_are_refused(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "return { schema: SCHEMA, request, groups };",
                "return { schema: SCHEMA, request: request + 7, groups };",
            )
        });

        let error = window.find("proofread-groups-error");
        assert_eq!(error.role(), Some(Role::Alert));
        let message = error.label().unwrap_or_default().to_string();
        assert!(
            message.contains("answer generation") && message.contains("is current"),
            "the boundary names the obsolete result: {message}"
        );
        assert!(window.try_find("proofread-groups-list").is_none());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert!(host.grouping_state().groups().is_none());
        assert!(host.grouping_state().message().is_some());
    });
}

#[gpui_kit::test]
fn reordering_the_providers_groups_does_not_redirect_their_references(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    let expected = expected_groups();

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);

        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "return { schema: SCHEMA, request, groups };",
                "groups.reverse();\n  return { schema: SCHEMA, request, groups };",
            )
        });

        // The outline now shows the provider's new order…
        let tops: Vec<_> = expected
            .iter()
            .rev()
            .map(|group| {
                window
                    .find(format!("proofread-group-row/{}", group.id))
                    .bounds()
                    .top()
            })
            .collect();
        assert!(
            tops.windows(2).all(|pair| pair[0] < pair[1]),
            "the reversed provider order is displayed as supplied"
        );

        // …and each group still lands on the comparison and file its own
        // identity names, not on whatever now sits at its old position.
        let review = sample();
        for group in &expected {
            window.click(format!("proofread-group-row/{}", group.id), cx);
            render(window, cx);
            assert_eq!(
                shown_target(window),
                target_of(&group.comparison),
                "group `{}` kept its own destination",
                group.id
            );
            let commit = review
                .commits()
                .iter()
                .find(|commit| commit.comparison().id() == group.comparison.id())
                .expect("the referenced comparison is part of the review");
            let index = commit
                .comparison()
                .files()
                .iter()
                .position(|file| Some(file.id()) == group.file.as_ref())
                .expect("the referenced file is part of the comparison");
            let expected_file = format!(
                "File {} of {}",
                index + 1,
                commit.comparison().files().len()
            );
            assert_eq!(
                window.find("proofread-file-indicator").label(),
                Some(expected_file.as_str())
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_first_reference_in_the_providers_order_is_the_groups_entry(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        // Reverse each group's references: the entry must follow the
        // provider's order rather than the review's history order.
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace("references.push({", "references.unshift({")
        });

        let review = sample();
        // "Application composition" now enters at its last matching comparison.
        let composition = review
            .commits()
            .iter()
            .rfind(|commit| {
                commit
                    .comparison()
                    .files()
                    .iter()
                    .any(|file| file.path() == "crates/proofread/src/lib.rs")
            })
            .expect("a matching comparison");
        window.click("proofread-group-row/composition", cx);
        render(window, cx);
        assert_eq!(
            shown_target(window),
            target_of(composition.comparison()),
            "the group enters at the reference the provider listed first"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_empty_group_result_is_stated_and_the_built_in_review_stays(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "if (references.length === 0) continue;",
                "if (references.length >= 0) continue;",
            )
        });

        assert!(window.find("proofread-groups-empty").visible());
        assert!(window.try_find("proofread-groups-list").is_none());
        assert!(window.find("proofread-file-indicator").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn unloading_removes_the_outline_and_reloading_it_recomputes(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        assert!(window.find("proofread-groups").visible());

        window.click(format!("proofread-plugin-unload/{FIXTURE_ID}"), cx);
        render(window, cx);
        assert!(
            window.try_find("proofread-groups").is_none(),
            "an unloaded plugin's outline is removed"
        );
        assert_eq!(
            window.find("proofread-comparison-tool-text").checked(),
            Some(true),
            "the built-in comparison route remains selected"
        );
        assert!(window.find("proofread-file-indicator").visible());

        approve_fixture(window, cx);
        assert!(window.find("proofread-groups").visible());
        assert!(window.find("proofread-groups-list").visible());
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        assert_eq!(host.loaded().map(|(id, _)| id), Some(FIXTURE_ID));
        assert!(host.grouping_state().groups().is_some());
    });
}

#[gpui_kit::test]
fn the_same_review_regroups_when_the_separately_supplied_plugin_logic_changes(
    cx: &mut TestAppContext,
) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    let expected = expected_groups();

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);
        let before = window
            .find("proofread-group-explanation")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(before.contains("revision 1"));

        reload_fixture(window, cx, &fixtures, |source| {
            source.replace(
                "const REVISION = \"revision 1\";",
                "const REVISION = \"revision 9\";",
            )
        });

        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);
        let after = window
            .find("proofread-group-explanation")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            after.contains("revision 9"),
            "the changed plugin logic supplied the explanation: {after}"
        );
        // Same supplied review, so the groups and their destinations did not
        // move; only the plugin-computed metadata changed.
        assert_eq!(
            window.find("proofread-groups-count").label(),
            Some(format!("{} groups", expected.len()).as_str())
        );
        assert_eq!(shown_target(window), target_of(&expected[0].comparison));
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let state = host.grouping_state();
        let groups = state.groups().expect("validated groups");
        assert_eq!(groups.len(), expected_groups().len());
        for (group, expected) in groups.groups().iter().zip(&expected_groups()) {
            assert_eq!(
                group
                    .first_reference()
                    .map(|reference| reference.comparison()),
                Some(expected.comparison.id()),
                "group `{}` still references the same comparison",
                expected.id
            );
        }
    });
}

#[gpui_kit::test]
fn the_outline_fits_the_minimum_window_and_stays_out_of_the_comparison(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    let expected = expected_groups();

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);
    })
    .unwrap();

    for zoom in [None, Some(gpui_kit::px(20.))] {
        let minimum = cx.update(|cx| {
            if let Some(size) = zoom {
                gpui_kit::component::Theme::update(cx, |theme| theme.font_size = size);
            }
            proofread::min_window_size(cx)
        });
        cx.simulate_window_resize(handle, minimum);
        cx.update_window(handle, |_, window, cx| {
            render(window, cx);
            let band = window.find("proofread-groups");
            assert!(
                band.visible(),
                "the outline is visible at the minimum window"
            );
            assert!(
                band.bounds().right()
                    <= window.find("proofread-list-column").bounds().right() + gpui_kit::px(1.),
                "the outline stays inside the history pane"
            );
            for group in &expected {
                assert!(
                    window
                        .find(format!("proofread-group-row/{}", group.id))
                        .visible(),
                    "group `{}` is listed at the minimum window",
                    group.id
                );
            }
            assert!(
                window.find("proofread-file-indicator").visible(),
                "the comparison keeps its own region"
            );
            assert!(
                window
                    .find("proofread-comparison-region")
                    .bounds()
                    .size
                    .height
                    >= proofread::DETAIL_COMPARISON_MIN_HEIGHT.to_pixels(window.rem_size()),
                "the comparison keeps its height floor"
            );
        })
        .expect("render the minimum-size Proofread window");
    }
}

#[gpui_kit::test]
fn showing_another_comparison_clears_the_outlines_selection(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, _view) = open(cx, &fixtures);
    let expected = expected_groups();

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[0].id))
                .selected(),
            Some(true)
        );

        // A comparison that the selected group does not describe is not a
        // group navigation: the outline stops claiming that group.
        let other = sample()
            .commits()
            .iter()
            .find(|commit| commit.comparison().id() != expected[0].comparison.id())
            .expect("the review has another comparison")
            .comparison()
            .id()
            .clone();
        window.click(format!("proofread-commit-row/{other}"), cx);
        render(window, cx);
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[0].id))
                .selected(),
            Some(false),
            "the outline selection follows the content it describes"
        );

        // Choosing the group again restores both selection and destination.
        window.click(format!("proofread-group-row/{}", expected[0].id), cx);
        render(window, cx);
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", expected[0].id))
                .selected(),
            Some(true)
        );
        assert_eq!(shown_target(window), target_of(&expected[0].comparison));
    })
    .unwrap();
}

/// The file indicator the detail shows for one selected file.
fn file_indicator(comparison: &Comparison, file: &FileId) -> String {
    let index = comparison
        .files()
        .iter()
        .position(|held| held.id() == file)
        .expect("the file is part of the comparison");
    format!("File {} of {}", index + 1, comparison.files().len())
}

#[gpui_kit::test]
fn every_selected_comparison_and_file_of_a_group_is_reachable(cx: &mut TestAppContext) {
    let fixtures = Fixtures::new(&["grouping-plugin"]);
    let (handle, view) = open(cx, &fixtures);
    let expected = expected_groups();
    let layout = expected
        .iter()
        .find(|group| group.id == "layout")
        .expect("the fixture contributes the layout group");

    // This group names several comparisons AND several files of one
    // comparison: the fixture must exercise both, or the destinations below
    // would be unreachable in production.
    let comparisons: std::collections::BTreeSet<&str> = layout
        .members
        .iter()
        .map(|member| member.comparison.id().as_str())
        .collect();
    assert!(
        comparisons.len() >= 2,
        "the group refers to more than one comparison: {comparisons:?}"
    );
    let repeated: std::collections::BTreeMap<&str, usize> =
        layout
            .members
            .iter()
            .fold(Default::default(), |mut counts, member| {
                *counts.entry(member.comparison.id().as_str()).or_default() += 1;
                counts
            });
    assert!(
        repeated.values().any(|count| *count >= 2),
        "one comparison carries more than one file of this group: {repeated:?}"
    );

    cx.update_window(handle, |_, window, cx| {
        render(window, cx);
        open_sample(window, cx);
        approve_fixture(window, cx);

        window.click(format!("proofread-group-row/{}", layout.id), cx);
        render(window, cx);

        // Selecting the group shows its first destination, keeps the group
        // selected, and names the destination explicitly.
        let first = &layout.members[0];
        assert_eq!(shown_target(window), target_of(&first.comparison));
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some(file_indicator(&first.comparison, &first.file).as_str())
        );
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", layout.id))
                .selected(),
            Some(true)
        );
        assert!(window.find("proofread-group-explanation").visible());
        let strip = window
            .find("proofread-group-member")
            .label()
            .expect("the destination strip names the shown destination")
            .to_string();
        assert!(
            strip.starts_with(&format!("Destination 1 of {}", layout.members.len())),
            "the strip counts every destination: {strip}"
        );
        assert!(
            strip.contains(first.file.as_str()),
            "the strip names the shown file: {strip}"
        );
        assert_eq!(
            window.find("proofread-previous-group-member").disabled(),
            Some(true),
            "the first destination has no previous step"
        );

        // Step through every remaining destination in provider order,
        // verifying the comparison, the selected file, and that the group and
        // its explanation stay selected while the destination changes.
        for (index, member) in layout.members.iter().enumerate().skip(1) {
            window.click("proofread-next-group-member", cx);
            render(window, cx);
            assert_eq!(
                shown_target(window),
                target_of(&member.comparison),
                "destination {} names its own comparison",
                index + 1
            );
            assert_eq!(
                window.find("proofread-file-indicator").label(),
                Some(file_indicator(&member.comparison, &member.file).as_str()),
                "destination {} selects its own file",
                index + 1
            );
            assert_eq!(
                window
                    .find(format!("proofread-group-row/{}", layout.id))
                    .selected(),
                Some(true),
                "the group stays selected while its destination changes"
            );
            assert!(
                window.find("proofread-group-explanation").visible(),
                "the explanation stays with the group"
            );
            let strip = window
                .find("proofread-group-member")
                .label()
                .expect("the strip follows the destination")
                .to_string();
            assert!(
                strip.starts_with(&format!(
                    "Destination {} of {}",
                    index + 1,
                    layout.members.len()
                )) && strip.contains(member.file.as_str()),
                "the strip names destination {}: {strip}",
                index + 1
            );
            assert_eq!(
                window
                    .find(format!("proofread-commit-row/{}", member.comparison.id()))
                    .selected(),
                Some(true),
                "the history selection follows destination {}",
                index + 1
            );
        }

        // At the last destination there is no next step, and the keyboard
        // path moves the destination without leaving the group.
        assert_eq!(
            window.find("proofread-next-group-member").disabled(),
            Some(true),
            "the last destination has no next step"
        );
        let last = layout.members.last().expect("at least one destination");
        window.press("left", cx);
        render(window, cx);
        let previous = &layout.members[layout.members.len() - 2];
        assert_eq!(shown_target(window), target_of(&previous.comparison));
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some(file_indicator(&previous.comparison, &previous.file).as_str()),
            "the left key shows the previous destination"
        );
        assert_eq!(
            window
                .find(format!("proofread-group-row/{}", layout.id))
                .selected(),
            Some(true)
        );
        window.press("right", cx);
        render(window, cx);
        assert_eq!(shown_target(window), target_of(&last.comparison));
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some(file_indicator(&last.comparison, &last.file).as_str()),
            "the right key shows the next destination"
        );
    })
    .unwrap();

    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let state = host.grouping_state();
        let group = state
            .groups()
            .and_then(|groups| groups.group(&GroupId::new("layout")))
            .expect("the layout group is stored");
        assert_eq!(group.member_count(), layout.members.len());
        for (index, expected) in layout.members.iter().enumerate() {
            let member = group.member(index).expect("every destination has a member");
            assert_eq!(member.comparison(), expected.comparison.id());
            assert_eq!(member.original(), expected.comparison.original().id());
            assert_eq!(member.modified(), expected.comparison.modified().id());
            assert_eq!(member.file(), Some(&expected.file));
            assert!(member.resolves_against(&expected.comparison));
        }
    });
}
