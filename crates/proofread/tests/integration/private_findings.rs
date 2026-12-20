use crate::support;

use proofread_github_standin::{GitHub, PrFile, PullRequest};

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window};
use proofread::{ExtensionSources, StateStore};
use tempfile::TempDir;

const LIB_BEFORE: &str = "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\nfn five() {}\n";
const LIB_AFTER: &str =
    "fn one() {}\nfn two() {}\nfn three() -> u8 { 3 }\nfn four() {}\nfn five() {}\nfn six() {}\n";

/// ```text
/// root --- main
///      \-- topic (edits src/lib.rs, renames a file, changes a binary file)
/// ```
struct Fixture {
    dir: TempDir,
    main_tip: String,
    topic_tip: String,
}

fn entry(path: &str, id: git2::Oid) -> git2::IndexEntry {
    git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100_644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn tree<'repo>(repository: &'repo git2::Repository, files: &[(&str, &[u8])]) -> git2::Tree<'repo> {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, bytes) in files {
        let id = repository.blob(bytes).expect("a blob");
        index.add(&entry(path, id)).expect("an entry");
    }
    let id = index.write_tree_to(repository).expect("a tree");
    repository.find_tree(id).expect("the tree")
}

fn fixture() -> Fixture {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let root_tree = tree(
        &repository,
        &[
            ("src/lib.rs", LIB_BEFORE.as_bytes()),
            ("moved-from.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 255]),
        ],
    );
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Open the workspace",
            &root_tree,
            &[],
        )
        .expect("the root commit");
    let root_commit = repository.find_commit(root).expect("the root");
    let topic_tree = tree(
        &repository,
        &[
            ("src/lib.rs", LIB_AFTER.as_bytes()),
            ("moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
    );
    let topic = repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            "Propose changes",
            &topic_tree,
            &[&root_commit],
        )
        .expect("the topic commit");
    // A second feature from the same root: another review of the same target.
    let extra_tree = tree(
        &repository,
        &[
            ("src/lib.rs", b"fn one() {}\nfn extra() {}\n"),
            ("moved-from.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 255]),
        ],
    );
    repository
        .commit(
            Some("refs/heads/extra"),
            &signature,
            &signature,
            "Propose something else",
            &extra_tree,
            &[&root_commit],
        )
        .expect("the extra commit");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(root_tree);
    drop(topic_tree);
    drop(extra_tree);
    Fixture {
        dir,
        main_tip: root.to_string(),
        topic_tip: topic.to_string(),
    }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.dir.path()
    }
}

struct Data {
    dir: TempDir,
}

impl Data {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("a temporary state directory"),
        }
    }

    fn open(&self, cx: &mut TestAppContext) -> AnyWindowHandle {
        let root = self.dir.path();
        self.open_with(
            ExtensionSources::at(root.join("plugins"), root.join("data")),
            cx,
        )
    }

    fn open_with(&self, sources: ExtensionSources, cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(proofread::init);
        let root = self.dir.path();
        let store = StateStore::at(root.join("state").join("workspace.json"));
        let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
        handle
    }

    fn drafts(&self) -> Vec<PathBuf> {
        let directory = self.dir.path().join("state").join("drafts");
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .map(|entry| entry.expect("an entry").path())
                    .filter(|path| !path.to_string_lossy().ends_with(".choices.json"))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn kept_beside(&self, draft: &Path) -> String {
        let choices = draft.with_extension("choices.json");
        std::fs::read_to_string(draft).expect("the draft")
            + &std::fs::read_to_string(choices).unwrap_or_default()
    }
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut Window, &mut gpui_kit::App) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window, cx)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = cx
        .update_window(handle, |_, window, _| {
            let mut labels = visible_labels(window);
            labels.extend(label_of(window, "proofread-plugin-error-message"));
            labels
        })
        .unwrap_or_default();
    panic!("the workspace did not reach the expected state within 30 s; it shows {seen:#?}");
}

fn label_of(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn sees(window: &Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn sees_part(window: &Window, part: &str) -> bool {
    visible_labels(window)
        .iter()
        .any(|label| label.contains(part))
}

fn visible_labels(window: &Window) -> Vec<String> {
    let mut labels = Vec::new();
    for role in [
        Role::Group,
        Role::ListItem,
        Role::Button,
        Role::Status,
        Role::Label,
    ] {
        for element in window.find_all_by_role(role) {
            if element.visible()
                && let Some(label) = support::name(&element)
            {
                labels.push(label.to_owned());
            }
        }
    }
    labels
}

fn finding_input(window: &Window) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
}

fn click_element(window: &mut Window, element: &ElementSnapshot, cx: &mut gpui_kit::App) {
    let center = element.bounds().center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    open_repository(cx, handle, fixture);
    compare(cx, handle, "main", "topic");
}

fn open_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window, _| support::can_compare(window));
}

fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(format!("proofread-branch-target/refs/heads/{target}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-target/refs/heads/{target}"), cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(format!("proofread-branch-feature/refs/heads/{feature}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-feature/refs/heads/{feature}"), cx);
    })
    .expect("choose the feature");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-title").is_some()
    });
}

fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = window
            .find_all_by_label(row)
            .into_iter()
            .find(|element| element.visible())
            .unwrap_or_else(|| panic!("a visible row named {row}"));
        click_element(window, &element, cx);
    })
    .expect("select the file");
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label(row)
            .iter()
            .any(|element| element.selected() == Some(true))
    });
}

#[gpui_kit::test]
fn a_finding_on_a_line_is_written_from_the_keyboard_and_shown_at_that_line(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    cx.update_window(handle, |_, window, cx| {
        // From the list to the diff. The first Down selects the first line of
        // the change, which is a changed line (line 3), not the context above
        // it; the next moves the selection to the line below it.
        window.press("enter", cx);
        window.press("down", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("c", cx);
        window.render_frame(cx);
        assert!(finding_input(window).is_some(), "the composer opens");
        assert_eq!(
            label_of(window, "proofread-composer-scope-line").as_deref(),
            Some("Line 4")
        );
    })
    .expect("the composer names the line");
    assert_eq!(
        suggestion_of(cx, handle),
        Some(fenced("fn four() {}")),
        "Suggest change copies the line"
    );
    cx.update_window(handle, |_, window, cx| {
        window.input("Why does this return a number?", cx);
        window.press("secondary-enter", cx);
    })
    .expect("write the finding");

    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on line 4 of src/lib.rs (modified side): Why does this return a number?",
        )
    });
}

#[gpui_kit::test]
fn ctrl_k_opens_the_palette_from_inside_the_finding_editor_and_escape_returns_to_the_words(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    press(cx, handle, "enter");
    press(cx, handle, "c");
    cx.update_window(handle, |_, window, cx| {
        assert!(finding_input(window).is_some(), "the finding editor opens");
        window.input("Half a thought", cx);
    })
    .expect("type in the editor");

    press(cx, handle, "secondary-k");
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.find("proofread-picker").visible(),
            "Ctrl+K opens the palette from inside a text field"
        );
        assert!(
            support::picker_input(window).is_some_and(|input| input.focused() == Some(true)),
            "the palette's query field has the keyboard"
        );
        window.input("sample", cx);
        window.press("escape", cx);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .expect("open and close the palette from the editor");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_none());
        assert!(
            finding_input(window).is_some_and(|input| input.focused() == Some(true)),
            "Esc returns the keyboard to the editor"
        );
        window.input(" and more", cx);
        window.press("secondary-enter", cx);
    })
    .expect("keep writing");
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on line 3 of src/lib.rs (modified side): Half a thought and more",
        )
    });
}

/// Each step is its own turn of the application, as a reviewer's keystrokes
/// are: a key's effects land once its handler has returned.
fn write_with_keys(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
    if key == "whole change" {
        // The whole change has no key: the editor offers it.
        support::write_finding_on(cx, handle, 2);
    } else {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press the command's key");
        cx.run_until_parked();
    }
    // The composer is drawn once the diff has scrolled to it.
    settle_until(cx, handle, |window, _| finding_input(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.input(words, cx);
        window.press("secondary-enter", cx);
    })
    .expect("write and save");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("the composer closes");
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn tab_to(window: &mut Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..150 {
        window.render_frame(cx);
        if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
            return;
        }
        window.press("tab", cx);
    }
    let focused: Vec<String> = window
        .elements()
        .into_iter()
        .filter(|element| element.focused() == Some(true))
        .filter_map(|element| element.path().last().map(ToString::to_string))
        .collect();
    panic!(
        "{id} is not reachable with Tab; the keyboard is at {focused:?}, and the element is \
         {:?}",
        window.try_find(id.to_owned()).map(|e| e.bounds())
    );
}

fn show_findings(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .expect("open the Findings tab");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-findings-tab").is_some()
            || window.try_find("proofread-findings-none").is_some()
    });
}

#[gpui_kit::test]
fn a_saved_finding_is_there_when_a_fresh_workspace_opens_the_same_review(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    write_with_keys(cx, handle, "c", "Remember to ask about the return type");
    settle_until(cx, handle, |window, _| {
        sees_part(window, "Remember to ask about the return type")
    });
    assert_eq!(data.drafts().len(), 1, "one draft file for the one review");
    let workspace = std::fs::read_to_string(data.dir.path().join("state").join("workspace.json"))
        .unwrap_or_default();
    assert!(
        !workspace.contains("Remember to ask"),
        "the draft is kept apart from the workspace's own state"
    );

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    open_file(&mut restarted, reopened, "Modified: src/lib.rs, 1 finding");
    settle_until(&mut restarted, reopened, |window, _| {
        sees(
            window,
            "Your finding on line 3 of src/lib.rs (modified side): Remember to ask about the return type",
        )
    });
    assert!(
        fixture.main_tip.len() == 40 && fixture.topic_tip.len() == 40,
        "the fixture's revisions are full ids"
    );
}

#[gpui_kit::test]
fn a_finding_can_be_written_on_a_file_with_no_text_diff(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    for (row, path, words) in [
        (
            "Renamed from moved-from.txt, no content change: moved.txt",
            "moved.txt",
            "Is the rename deliberate?",
        ),
        (
            "Modified, binary file, no text diff: assets/logo.bin",
            "assets/logo.bin",
            "Who regenerated the logo?",
        ),
    ] {
        open_file(cx, handle, row);
        write_with_keys(cx, handle, "shift-c", words);
        let card = format!("Your finding on file {path}: {words}");
        settle_until(cx, handle, |window, _| sees(window, &card));
    }

    cx.update_window(handle, |_, window, _| {
        let rows = visible_labels(window);
        assert!(
            rows.iter()
                .any(|row| row
                    == "Renamed from moved-from.txt, no content change: moved.txt, 1 finding"),
            "the rename's row says it has a finding, in words: {rows:#?}"
        );
        assert!(
            rows.iter().any(|row| row
                == "Modified, binary file, no text diff: assets/logo.bin, 1 finding"),
            "the binary file's row says it has a finding"
        );
        assert!(
            rows.iter()
                .all(|row| row != "Modified: src/lib.rs, 1 finding"),
            "a file with no finding says nothing"
        );
    })
    .expect("rows");
}

#[gpui_kit::test]
fn single_keys_are_letters_in_the_finding_editor(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    let words = "see [1] and n p r u ] [";
    let before = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-file-indicator")
        })
        .expect("the file on show");
    write_with_keys(cx, handle, "whole change", words);
    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-indicator"),
            before,
            "typing `[` and `]` moved no file"
        );
        assert!(
            sees_part(window, words),
            "every character, the brackets too, is in the finding"
        );
    })
    .expect("the finding holds what was typed");
}

#[gpui_kit::test]
fn a_finding_on_the_whole_comparison_is_pinned_and_listed_in_the_findings_tab(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-draft-panel").is_none(),
            "nothing but the header and the pinned strip sits above the diff"
        );
        assert!(window.try_find("proofread-whole-change").is_none());
    })
    .expect("no panel by default");
    write_with_keys(
        cx,
        handle,
        "whole change",
        "Overall this is a clear change.",
    );
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label("Findings · 1")
            .iter()
            .any(|tab| tab.visible())
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-whole-change").is_some(),
            "the finding is pinned above the diff"
        );
    })
    .expect("the strip");

    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::finding_rows(window)
                .iter()
                .any(|(_, row)| row
                    .contains("the whole comparison: Overall this is a clear change.")),
            "the tab lists it: {:#?}",
            support::finding_rows(window)
        );
    })
    .expect("the findings tab");
}

#[gpui_kit::test]
fn the_findings_tab_draws_a_count_only_once_there_is_a_finding(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, "Findings · 0"), "the tab still says zero");
        assert!(
            window.try_find("proofread-tab-count/Findings").is_none(),
            "no pill for zero"
        );
    })
    .expect("an empty draft");
    write_with_keys(
        cx,
        handle,
        "whole change",
        "Overall this is a clear change.",
    );
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-tab-count/Findings").is_some()
    });
}

#[gpui_kit::test]
fn a_local_branch_review_has_no_forge_to_submit_to_and_the_tab_offers_no_selection(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    write_with_keys(cx, handle, "whole change", "Stays on this device.");
    show_findings(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-finding-row/finding-1").is_some()
                && window
                    .try_find("proofread-finding-select/finding-1")
                    .is_none()
                && window.try_find("proofread-finish-send").is_none(),
            "the tab offers neither a selection nor a submission"
        );
    })
    .expect("the draft");
    press(cx, handle, "s");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-finish").is_some());
        assert_eq!(
            window
                .within("proofread-finish-destinations")
                .find(0usize)
                .disabled(),
            Some(true)
        );
        let why = label_of(window, "proofread-finish-destination-reason").expect("a reason");
        assert!(
            why.contains("local branch review has no pull request"),
            "{why}"
        );
    })
    .expect("the panel");
}

#[gpui_kit::test]
fn each_kind_of_finding_is_edited_and_removed_from_its_card_with_the_keyboard(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    // Tall enough for the cards above the diff and a composer in it.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
    );
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    write_with_keys(cx, handle, "whole change", "comparison words");
    write_with_keys(cx, handle, "shift-c", "file words");
    write_with_keys(cx, handle, "c", "line words");
    settle_until(cx, handle, |window, _| {
        sees_part(window, "line 3 of src/lib.rs (modified side): line words")
    });

    for (id, before, after) in [
        (
            "finding-1",
            "the whole comparison: comparison words",
            "the whole comparison: comparison reworded",
        ),
        (
            "finding-2",
            "file src/lib.rs: file words",
            "file src/lib.rs: file reworded",
        ),
        (
            "finding-3",
            "line 3 of src/lib.rs (modified side): line words",
            "line 3 of src/lib.rs (modified side): line reworded",
        ),
    ] {
        cx.update_window(handle, |_, window, cx| {
            assert!(sees_part(window, before), "{before}");
            tab_to(window, cx, &format!("proofread-finding-edit/{id}"));
            window.press("enter", cx);
        })
        .expect("choose Edit");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let input = finding_input(window).expect("Edit opens the editor");
            assert_eq!(input.focused(), Some(true), "the keyboard is in the text");
            window.press("secondary-a", cx);
            window.input(after.rsplit(": ").next().unwrap(), cx);
            window.press("secondary-enter", cx);
        })
        .expect("rewrite");
        cx.run_until_parked();
        settle_until(cx, handle, |window, _| sees_part(window, after));
        cx.update_window(handle, |_, window, _| {
            assert!(!sees_part(window, before), "the old words are gone");
        })
        .expect("edited");
    }

    for id in ["finding-3", "finding-2", "finding-1"] {
        show_findings(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, &format!("proofread-finding-row/{id}"));
            window.press("enter", cx);
        })
        .expect("choose the finding");
        cx.run_until_parked();
        settle_until(cx, handle, |window, _| {
            window
                .try_find(format!("proofread-finding-more/{id}"))
                .is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            // The card's menu, reached with Tab and opened and chosen with
            // the keys: Remove is its first entry.
            tab_to(window, cx, &format!("proofread-finding-more/{id}"));
            window.press("enter", cx);
            window.render_frame(cx);
            window.press("down", cx);
            window.press("enter", cx);
        })
        .expect("remove");
        cx.run_until_parked();
        settle_until(cx, handle, |window, _| {
            window.try_find(format!("proofread-finding/{id}")).is_none()
        });
    }
    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-findings-empty").is_some());
        assert!(
            !sees_part(window, "Your finding on "),
            "no card is left in the diff or above it"
        );
        assert!(sees(window, "Findings · 0"));
    })
    .expect("empty");
}

/// Click Suggest change and return the field's text, then empty the field so
/// the words a test types next stand alone.
fn suggestion_of(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
    click(cx, handle, "proofread-composer-suggest-change");
    let text = cx
        .update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-composer-line").is_none(),
                "the composer no longer quotes the line"
            );
            finding_input(window).and_then(|input| input.value().map(str::to_owned))
        })
        .expect("read the field");
    press(cx, handle, "secondary-a");
    press(cx, handle, "backspace");
    text
}

fn fenced(lines: &str) -> String {
    format!("```suggestion\n{lines}\n```")
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| window.click(id.to_owned(), cx))
        .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn card_notes(window: &Window, id: &str) -> Vec<String> {
    (0..8)
        .filter_map(|index| {
            window
                .try_find(format!("proofread-finding-note{index}/{id}"))
                .and_then(|note| note.label().map(str::to_owned))
        })
        .collect()
}

fn click_label(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = support::find_all_by_name(window, label)
            .into_iter()
            .find(|element| element.visible())
            .unwrap_or_else(|| panic!("a visible element named {label}"));
        click_element(window, &element, cx);
    })
    .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn type_and_save(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str, replace: bool) {
    cx.update_window(handle, |_, window, cx| {
        assert!(finding_input(window).is_some(), "the editor is open");
        if replace {
            window.press("secondary-a", cx);
        }
        window.input(words, cx);
    })
    .expect("type");
    click(cx, handle, "proofread-composer-save");
}

#[gpui_kit::test]
fn a_finding_on_a_line_is_written_edited_and_removed_with_the_pointer(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    click_label(cx, handle, "Select Modified line 3");
    support::write_finding_on(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-composer-scope-line").as_deref(),
            Some("Line 3")
        );
    })
    .expect("the editor names the line");
    assert_eq!(
        suggestion_of(cx, handle),
        Some(fenced("fn three() -> u8 { 3 }"))
    );
    type_and_save(cx, handle, "Please justify the new signature.", false);
    let card =
        "Your finding on line 3 of src/lib.rs (modified side): Please justify the new signature.";
    settle_until(cx, handle, |window, _| sees(window, card));

    click(cx, handle, "proofread-finding-edit/finding-1");
    type_and_save(cx, handle, "Signature justified.", true);
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on line 3 of src/lib.rs (modified side): Signature justified.",
        ) && !sees(window, card)
    });

    support::remove_from_card(cx, handle, "finding-1");
    settle_until(cx, handle, |window, _| {
        !sees_part(window, "Your finding on ")
    });
}

#[gpui_kit::test]
fn a_finding_can_be_written_on_the_original_side_of_a_line(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    // The diff's own add control sits beside each side's line; the original
    // side is the left one.
    cx.update_window(handle, |_, window, cx| {
        let mut adds: Vec<ElementSnapshot> = window
            .find_all_by_label("Add annotation to line 3")
            .into_iter()
            .collect();
        adds.sort_by(|a, b| {
            a.bounds()
                .center()
                .x
                .partial_cmp(&b.bounds().center().x)
                .expect("positions compare")
        });
        assert_eq!(adds.len(), 2, "one control for each side of the line");
        click_element(window, &adds[0], cx);
    })
    .expect("add on the original side");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-composer-scope-line").as_deref(),
            Some("Line 3")
        );
    })
    .expect("the editor names the original line");
    type_and_save(cx, handle, "What was wrong with the old one?", false);
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on line 3 of src/lib.rs (original side): What was wrong with the old one?",
        )
    });
}

#[gpui_kit::test]
fn the_finding_button_writes_on_a_file_that_has_no_line_to_write_on(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(
        cx,
        handle,
        "Modified, binary file, no text diff: assets/logo.bin",
    );
    click(cx, handle, "proofread-write-finding");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .try_find("proofread-composer-scope-file")
                .and_then(|segment| segment.checked()),
            Some(true),
            "the file is what is left to write on"
        );
    })
    .expect("the editor is open");
    type_and_save(cx, handle, "Is this logo licensed?", false);
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on file assets/logo.bin: Is this logo licensed?",
        )
    });
}

#[gpui_kit::test]
fn findings_on_a_file_and_the_comparison_are_written_edited_and_removed_with_the_pointer(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    support::write_finding_on(cx, handle, 1);
    type_and_save(cx, handle, "File words", false);
    settle_until(cx, handle, |window, _| {
        sees(window, "Your finding on file src/lib.rs: File words")
    });
    click(cx, handle, "proofread-finding-edit/finding-1");
    type_and_save(cx, handle, "File reworded", true);
    settle_until(cx, handle, |window, _| {
        sees(window, "Your finding on file src/lib.rs: File reworded")
    });

    support::write_finding_on(cx, handle, 2);
    type_and_save(cx, handle, "Comparison words", false);
    show_findings(cx, handle);
    settle_until(cx, handle, |window, _| {
        sees_part(window, "the whole comparison: Comparison words")
    });
    click(cx, handle, "proofread-finding-edit/finding-2");
    type_and_save(cx, handle, "Comparison reworded", true);
    settle_until(cx, handle, |window, _| {
        sees_part(window, "the whole comparison: Comparison reworded")
    });

    support::remove_from_card(cx, handle, "finding-2");
    support::remove_from_card(cx, handle, "finding-1");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-findings-empty").is_some()
            && !sees_part(window, "Your finding on ")
    });
}

#[gpui_kit::test]
fn a_finding_need_not_be_a_defect_and_records_what_it_was_written_against(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    press(cx, handle, "enter");
    write_with_keys(cx, handle, "c", "Nice use of a default here.");

    let saved = std::fs::read_to_string(&data.drafts()[0]).expect("the draft");
    assert!(saved.contains(&fixture.main_tip), "{saved}");
    assert!(saved.contains(&fixture.topic_tip), "{saved}");
    assert!(saved.contains("fn three() -> u8 { 3 }"), "{saved}");

    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let labels = visible_labels(window);
        assert!(
            support::finding_rows(window)
                .iter()
                .any(|(_, row)| row.contains("Nice use of a default here.")),
            "the observation is in the Findings tab"
        );
        for label in &labels {
            let lower = label.to_lowercase();
            assert!(
                !lower.contains("issue") && !lower.contains("bug"),
                "findings are not issues or bugs: {label}"
            );
        }
    })
    .expect("the tab");
    support::show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let labels = visible_labels(window);
        assert!(sees(window, "Modified: src/lib.rs, 1 finding"));
        assert!(
            sees(window, "1 finding"),
            "the row says `1 finding` as a labelled count"
        );
        assert!(
            !labels.iter().any(|label| label.ends_with(", reviewed")),
            "writing a finding does not mark anything reviewed"
        );
        assert!(
            label_of(window, "proofread-files-coverage")
                .is_some_and(|footer| footer.starts_with("0 of ")),
            "writing a finding does not mark anything reviewed"
        );
    })
    .expect("the files");
}

#[gpui_kit::test]
fn drafts_of_two_reviews_stay_apart_and_a_corrupt_draft_loses_nothing_else(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    open_repository(cx, handle, &fixture);

    compare(cx, handle, "main", "topic");
    write_with_keys(cx, handle, "whole change", "About topic into main");
    compare(cx, handle, "main", "extra");
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "Findings · 0"),
            "another review starts with a draft of its own"
        );
    })
    .expect("a fresh draft");
    write_with_keys(cx, handle, "whole change", "About main into extra");
    assert_eq!(data.drafts().len(), 2, "one saved draft for each review");

    compare(cx, handle, "main", "topic");
    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees_part(
            window,
            "the whole comparison: About topic into main"
        ));
        assert!(!sees_part(window, "About main into extra"));
    })
    .expect("the first review's draft");

    let spoiled = data
        .drafts()
        .into_iter()
        .find(|path| {
            std::fs::read_to_string(path)
                .map(|text| text.contains("About topic into main"))
                .unwrap_or(false)
        })
        .expect("the first review's draft file");
    std::fs::write(&spoiled, b"{ this is not a draft").expect("spoil the file");
    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(
                sees(window, "Findings · 0"),
                "an unreadable draft is an empty one, not a failed workspace"
            );
        })
        .expect("an empty draft");
    write_with_keys(&mut restarted, reopened, "whole change", "Starting again");
    compare(&mut restarted, reopened, "main", "extra");
    show_findings(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees_part(
                window,
                "the whole comparison: About main into extra"
            ));
        })
        .expect("the other review is untouched");
}

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        head_ref: "pr-reader",
        head_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
        merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        files: vec![PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some("fn one() {}\n"),
            new: Some("fn one() {}\nfn two_reader() {}\n"),
        }],
    }
}

fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("the first frame");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("open the pull request");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
    });
}

fn pull_request_sources(data: &Data, api: &str) -> ExtensionSources {
    let root = data.dir.path();
    ExtensionSources::at(root.join("plugins"), root.join("data"))
        .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"))
        .with_forge_api_base("github", api.to_owned())
}

#[gpui_kit::test]
fn private_findings_on_a_pull_request_never_reach_the_forge(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let data = Data::new();
    let handle = data.open_with(pull_request_sources(&data, &github.url()), cx);
    // Tall enough for the reading chrome and a finding card under its line.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(1400.)),
    );
    open_pull_request(cx, handle);
    open_file(cx, handle, "Modified: src/lib.rs");
    let opened = github.received();
    assert!(!opened.is_empty(), "the pull request was read");
    assert!(
        opened.iter().all(|request| request.method == "GET"),
        "opening only reads"
    );

    write_with_keys(cx, handle, "whole change", "Overall: reads well.");
    write_with_keys(cx, handle, "shift-c", "About the file as a whole.");
    // The file's card sits under its header: edit it while the header is on
    // screen, before a line further down is written on.
    click(cx, handle, "proofread-finding-edit/finding-2");
    type_and_save(cx, handle, "About the file, reworded.", true);
    write_with_keys(cx, handle, "c", "About a line.");
    support::remove_from_card(cx, handle, "finding-3");
    // The file's card is under its header: the file's row brings the header up.
    open_file(cx, handle, "Modified: src/lib.rs, 1 finding");
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Your finding on file src/lib.rs: About the file, reworded.",
        ) && !sees_part(window, "About a line.")
    });
    assert_eq!(
        github.received().len(),
        opened.len(),
        "writing, editing and removing findings made no request to the forge"
    );

    assert_eq!(data.drafts().len(), 1);
    let mut restarted = cx.new_app();
    let reopened = data.open_with(pull_request_sources(&data, &github.url()), &mut restarted);
    open_pull_request(&mut restarted, reopened);
    show_findings(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees_part(
                window,
                "the whole comparison: Overall: reads well."
            ));
            assert!(sees_part(
                window,
                "file src/lib.rs: About the file, reworded."
            ));
        })
        .expect("the pull request's draft");
}

#[gpui_kit::test]
fn the_findings_tab_leads_to_each_finding_where_it_was_written(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    write_with_keys(cx, handle, "c", "A line of the library");
    open_file(
        cx,
        handle,
        "Renamed from moved-from.txt, no content change: moved.txt",
    );
    write_with_keys(cx, handle, "shift-c", "About the rename");
    open_file(
        cx,
        handle,
        "Modified, binary file, no text diff: assets/logo.bin",
    );

    show_findings(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-finding-row/finding-1");
        window.press("enter", cx);
    })
    .expect("go to the line finding");
    settle_until(cx, handle, |window, _| {
        support::read_path(window).as_deref() == Some("src/lib.rs")
            && sees(
                window,
                "Your finding on line 3 of src/lib.rs (modified side): A line of the library",
            )
    });

    click(cx, handle, "proofread-finding-row/finding-2");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 3 of 3")
            && window.try_find("proofread-file-path/moved.txt").is_some()
            && sees(window, "Your finding on file moved.txt: About the rename")
    });
}

const TOPIC_FILES: [(&str, &[u8]); 3] = [
    ("src/lib.rs", LIB_AFTER.as_bytes()),
    ("moved.txt", b"same words\n"),
    ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
];

fn push_to_topic(fixture: &Fixture, files: &[(&str, &[u8])], message: &str) -> git2::Oid {
    let repository = git2::Repository::open(fixture.path()).expect("the repository");
    let signature = git2::Signature::new(
        "Grace",
        "grace@example.com",
        &git2::Time::new(1_709_550_000, 0),
    )
    .expect("a signature");
    let parent = repository
        .find_reference("refs/heads/topic")
        .and_then(|reference| reference.peel_to_commit())
        .expect("topic");
    let tree = tree(&repository, files);
    repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            message,
            &tree,
            &[&parent],
        )
        .expect("the pushed commit")
}

fn short_id(id: impl std::fmt::Display) -> String {
    id.to_string().chars().take(7).collect()
}

fn tick(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn label_for(window: &Window, id: String) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn notice_of(window: &Window) -> Option<String> {
    label_of(window, "proofread-revision-notice")
}

fn on_screen(window: &Window) -> Vec<String> {
    let mut labels = visible_labels(window);
    labels.retain(|label| {
        !label.starts_with("The feature branch")
            && !label.starts_with("The target branch")
            && !label.contains("Update review")
            && !label.starts_with("Not now")
    });
    labels.sort();
    labels
}

#[gpui_kit::test]
fn a_push_while_a_finding_is_being_written_is_announced_and_changes_nothing_on_screen(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "c");
    cx.update_window(handle, |_, window, cx| {
        assert!(finding_input(window).is_some(), "the editor is open");
        window.input("half a thought", cx);
    })
    .expect("type");
    cx.run_until_parked();

    let before = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(notice_of(window).is_none(), "nothing is announced yet");
            (
                on_screen(window),
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                support::pinned_side(window, "Feature"),
                label_of(window, "proofread-file-indicator"),
                support::change_indicator(window),
                support::pinned_side(window, "Target"),
            )
        })
        .expect("before");
    let old_tip = fixture.topic_tip.clone();
    let mut files = TOPIC_FILES.to_vec();
    files[0] = ("src/lib.rs", b"changed by someone else\n");
    let pushed = push_to_topic(&fixture, &files, "A newer commit");

    tick(cx, handle);
    let expected = format!(
        "The feature branch moved: {} → {} (1 new commit)",
        short_id(&old_tip),
        short_id(pushed)
    );
    settle_until(cx, handle, |window, _| {
        notice_of(window).as_deref() == Some(expected.as_str())
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            finding_input(window).is_some_and(|input| input.focused() == Some(true)),
            "the finding editor keeps the keyboard"
        );
        let after = (
            on_screen(window),
            finding_input(window).and_then(|input| input.value().map(str::to_owned)),
            support::pinned_side(window, "Feature"),
            label_of(window, "proofread-file-indicator"),
            support::change_indicator(window),
            support::pinned_side(window, "Target"),
        );
        assert_eq!(
            after.1.as_deref(),
            Some("half a thought"),
            "the words are untouched"
        );
        assert_eq!(
            after.2, before.2,
            "the pinned feature id on screen did not change"
        );
        assert_eq!(after.3, before.3, "the selected file did not change");
        assert_eq!(after.4, before.4, "the current change did not change");
        assert_eq!(
            after.5, before.5,
            "the comparison still names the pinned revisions"
        );
        assert_eq!(after.0, before.0, "no text of the review changed");
        assert!(
            window.try_find("proofread-revision-update").is_some(),
            "Update review is offered"
        );
        assert!(
            sees_part(window, "fn three() -> u8 { 3 }"),
            "the diff still shows the old content"
        );
    })
    .expect("after");
}

/// The index and every working file of the fixture, which a review must never
/// touch, and the commit its checkout stands on.
type CheckoutState = (Vec<u8>, Vec<(PathBuf, Vec<u8>)>, String);

fn checkout_state(fixture: &Fixture) -> CheckoutState {
    fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(directory).expect("a directory") {
            let path = entry.expect("an entry").path();
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if path.is_dir() {
                collect(root, &path, files);
            } else {
                files.push((
                    path.strip_prefix(root).expect("relative").to_path_buf(),
                    std::fs::read(&path).expect("a file"),
                ));
            }
        }
    }
    let mut files = Vec::new();
    collect(fixture.path(), fixture.path(), &mut files);
    files.sort();
    let repository = git2::Repository::open(fixture.path()).expect("the repository");
    let head = repository
        .head()
        .expect("a head")
        .target()
        .expect("a target");
    (
        std::fs::read(fixture.path().join(".git").join("index")).unwrap_or_default(),
        files,
        head.to_string(),
    )
}

/// The library as someone else pushes it: two lines above, and `three` edited.
const LIB_PUSHED: &str = "// header\n// more header\nfn one() {}\nfn two() {}\nfn three() -> u16 { 3 }\nfn four() {}\nfn five() {}\nfn six() {}\n";

fn press_key(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    press(cx, handle, key);
}

#[gpui_kit::test]
fn updating_a_review_keeps_every_finding_and_says_where_each_one_went(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    // Tall enough for the composer and the cards between the lines.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
    );
    review_topic(cx, handle, &fixture);

    write_with_keys(cx, handle, "whole change", "Overall: a clear change.");
    open_file(
        cx,
        handle,
        "Modified, binary file, no text diff: assets/logo.bin",
    );
    write_with_keys(cx, handle, "shift-c", "Who regenerated the logo?");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    // The line the push will edit, and the last line, which only moves.
    write_with_keys(cx, handle, "c", "Why this return type?");
    click_label(cx, handle, "Select Modified line 6");
    write_with_keys(cx, handle, "c", "Is six needed?");
    let state_before = checkout_state(&fixture);
    let old_tip = fixture.topic_tip.clone();

    let pushed = push_to_topic(
        &fixture,
        &[
            ("src/lib.rs", LIB_PUSHED.as_bytes()),
            ("moved.txt", b"same words\n"),
            // The logo goes back to what main has, so it leaves the review.
            ("assets/logo.bin", &[0, 1, 2, 3, 255]),
        ],
        "Edit the library, drop the logo change",
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice_of(window).is_some());
    press_key(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });

    // The unmatched finding sits under its file's header: the file's row brings
    // the header to the top.
    open_file(
        cx,
        handle,
        "Modified: src/lib.rs, 2 findings, changed since your last read",
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let expected = format!(
            "Updated · feature {} → {} · 1 file changed since your last read · 1 file left the review · src/lib.rs changed in this update, so you are at the top of the file.",
            short_id(&old_tip),
            short_id(pushed)
        );
        assert_eq!(
            label_of(window, "proofread-update-summary").as_deref(),
            Some(expected.as_str())
        );
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short_id(pushed)).as_str()),
            "the review is pinned to the new revision"
        );
        assert!(
            window
                .find_all_by_label("Modified: src/lib.rs, 2 findings, changed since your last read")
                .iter()
                .any(|row| row.visible()),
            "the changed file's row says so"
        );
        assert!(
            sees_part(window, "fn three() -> u16 { 3 }"),
            "the diff shows the pushed text"
        );
        assert_eq!(
            window
                .try_find("proofread-finding-whose/finding-3")
                .and_then(|whose| whose.label().map(str::to_owned))
                .as_deref(),
            Some("Your finding · not found in this review"),
            "{:#?}",
            visible_labels(window)
        );
        let notes = card_notes(window, "finding-3");
        assert!(
            notes
                .iter()
                .any(|note| note.contains("It said: fn three() -> u8 { 3 }")),
            "what it was written on: {notes:#?}"
        );
        assert!(
            notes.iter().any(|note| note.starts_with("Written on ")),
            "the revisions it was written on: {notes:#?}"
        );
        assert!(
            window.try_find("proofread-finding-place/finding-3").is_some()
                && window.try_find("proofread-finding-keep/finding-3").is_some(),
            "the card offers to place or keep it"
        );
        assert!(window.try_find("proofread-finding/finding-1").is_some());
        assert!(window.try_find("proofread-finding/finding-2").is_none());
    })
    .expect("after the update");

    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, "Findings · 4"));
        let rows = support::finding_rows(window);
        assert_eq!(rows.len(), 4, "{rows:#?}");
        let row = |part: &str| {
            rows.iter()
                .find(|(_, row)| row.contains(part))
                .unwrap_or_else(|| panic!("a row with {part}: {rows:#?}"))
                .1
                .clone()
        };
        assert!(row("Overall: a clear change.").contains("the whole comparison: "));
        let logo = row("Who regenerated the logo?");
        assert!(
            logo.contains("file assets/logo.bin, no longer in this review"),
            "{logo}"
        );
        assert!(
            logo.contains("Written against "),
            "what it was written on: {logo}"
        );
        assert!(
            window
                .try_find("proofread-findings-keep/finding-2")
                .is_some()
                && window
                    .try_find("proofread-findings-remove/finding-2")
                    .is_some()
                && window
                    .try_find("proofread-findings-place/finding-2")
                    .is_none(),
            "a finding about a file that left offers keep and remove, and no line to place on"
        );
        assert!(
            row("Why this return type?")
                .contains("line 3 of src/lib.rs (modified side), not found in this review")
        );
        assert!(
            row("Why this return type?")
                .contains("The line this was written on changed or is gone in this review.")
        );
        assert!(row("Why this return type?").contains("It said: fn three() -> u8 { 3 }"));
        assert!(
            row("Is six needed?")
                .contains("line 8 of src/lib.rs (modified side), moved from line 6")
        );
    })
    .expect("the draft");

    click(cx, handle, "proofread-finding-row/finding-4");
    settle_until(cx, handle, |window, _| sees_part(window, "Is six needed?"));
    cx.update_window(handle, |_, window, _| {
        assert!(sees_part(
            window,
            "Your finding on line 8 of src/lib.rs (modified side), moved from line 6: Is six needed?"
        ));
        assert!(!sees_part(
            window,
            "Your finding on line 3 of src/lib.rs (modified side): Why this return type?"
        ));
        assert!(
            card_notes(window, "finding-4")
                .iter()
                .any(|note| note == "Moved from line 6 by the update."),
            "the moved finding says where it was: {:#?}",
            card_notes(window, "finding-4")
        );
    })
    .expect("cards");

    assert_eq!(checkout_state(&fixture), state_before);
    let drafts = data.drafts();
    assert_eq!(drafts.len(), 1, "the review kept its one draft");
    let saved = std::fs::read_to_string(&drafts[0]).expect("the draft");
    assert!(saved.contains("Why this return type?"));
    assert!(saved.contains("\"state\": \"unmatched\""));
    assert!(
        saved.contains("fn three() -> u8 { 3 }"),
        "the original line text is kept"
    );
}

/// Review `topic`, write line findings on lines 3, 4 and 5 of the library, and
/// let someone push an edit to line 3 that breaks all three anchors.
fn with_three_anchors_broken(
    cx: &mut TestAppContext,
    data: &Data,
    fixture: &Fixture,
) -> (AnyWindowHandle, git2::Oid) {
    let handle = data.open(cx);
    // Tall enough that every line stays on screen under its neighbours' cards.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1600.)),
    );
    review_topic(cx, handle, fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    write_with_keys(cx, handle, "c", "About three");
    for (line, words) in [(4, "About four"), (5, "About five")] {
        click_label(cx, handle, &format!("Select Modified line {line}"));
        write_with_keys(cx, handle, "c", words);
    }
    let pushed = push_to_topic(
        fixture,
        &[
            ("src/lib.rs", LIB_PUSHED_IN_PLACE.as_bytes()),
            ("moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
        "Edit line three",
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice_of(window).is_some());
    press_key(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    (handle, pushed)
}

/// The library with only line three edited, so no line moves.
const LIB_PUSHED_IN_PLACE: &str =
    "fn one() {}\nfn two() {}\nfn three() -> u16 { 3 }\nfn four() {}\nfn five() {}\nfn six() {}\n";

#[gpui_kit::test]
fn the_reviewer_decides_what_becomes_of_a_finding_whose_line_was_not_found(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let (handle, _) = with_three_anchors_broken(cx, &data, &fixture);

    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        for (id, words) in [
            ("finding-1", "About three"),
            ("finding-2", "About four"),
            ("finding-3", "About five"),
        ] {
            let row = label_for(window, format!("proofread-finding-row/{id}"))
                .unwrap_or_else(|| panic!("a row for {id}"));
            assert!(row.contains(words), "{row}");
            assert!(
                row.contains("not found in this review"),
                "nothing was silently placed: {row}"
            );
            assert!(
                !row.starts_with("file "),
                "it was not turned into a file finding: {row}"
            );
        }
    })
    .expect("all three are unmatched");

    click_label(cx, handle, "Select Modified line 3");
    click(cx, handle, "proofread-findings-place/finding-1");
    click(cx, handle, "proofread-findings-keep/finding-2");
    click(cx, handle, "proofread-findings-remove/finding-3");
    cx.update_window(handle, |_, window, _| {
        let row = |id: &str| label_for(window, format!("proofread-finding-row/{id}"));
        let placed = row("finding-1").expect("the placed finding");
        assert!(
            placed.starts_with("Your finding on line 3 of src/lib.rs (modified side): About three"),
            "{placed}"
        );
        assert!(!placed.contains("not found"), "{placed}");
        assert!(
            placed.contains("It said") || placed.contains("the line said: fn three() -> u8 { 3 }"),
            "what it was written on is kept as history: {placed}"
        );
        let kept = row("finding-2").expect("the kept finding");
        assert!(kept.contains("not found in this review"), "{kept}");
        assert!(kept.contains("You kept it as it is."), "{kept}");
        assert!(
            window
                .try_find("proofread-findings-keep/finding-2")
                .is_none(),
            "a kept finding is not offered Keep again"
        );
        assert!(row("finding-3").is_none(), "the removed finding is gone");
    })
    .expect("the three choices");

    let saved = std::fs::read_to_string(&data.drafts()[0]).expect("the draft");
    assert!(saved.contains("\"placed\": true"), "{saved}");
    assert!(saved.contains("fn three() -> u8 { 3 }"), "{saved}");
    assert!(saved.contains("\"kept\": true"), "{saved}");
    assert!(!saved.contains("About five"), "{saved}");
}

#[gpui_kit::test]
fn a_file_the_new_comparison_records_as_renamed_keeps_its_findings(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    click_label(cx, handle, "Select Modified line 4");
    write_with_keys(cx, handle, "c", "About four");
    write_with_keys(cx, handle, "shift-c", "About the library as a whole");

    push_to_topic(
        &fixture,
        &[
            ("src/library.rs", LIB_AFTER.as_bytes()),
            ("moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
        "Rename the library",
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice_of(window).is_some());
    press_key(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    show_findings(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = support::finding_rows(window);
        for (words, place) in [
            ("About the library as a whole", "file src/library.rs"),
            ("About four", "line 4 of src/library.rs (modified side)"),
        ] {
            let (_, row) = rows
                .iter()
                .find(|(_, row)| row.contains(words))
                .unwrap_or_else(|| panic!("a row for {words}: {rows:#?}"));
            assert!(
                row.starts_with(&format!("Your finding on {place}")),
                "{row}"
            );
            assert!(!row.contains("not found"), "{row}");
        }
    })
    .expect("followed the rename");
}

#[gpui_kit::test]
fn a_restart_after_an_update_shows_the_updated_review_with_the_same_findings_and_flags(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let (handle, pushed) = with_three_anchors_broken(cx, &data, &fixture);
    let summary = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-update-summary")
        })
        .expect("the summary")
        .expect("an update summary");
    show_findings(cx, handle);
    let rows_before = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (1..=3)
                .map(|n| label_for(window, format!("proofread-finding-row/finding-{n}")))
                .collect::<Vec<_>>()
        })
        .expect("rows");
    // The tab open is what the restart brings back; the files are read again
    // from their own tab.
    support::show_files(cx, handle);

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.run_until_parked();
    restarted
        .update_window(reopened, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                support::pinned_side(window, "Feature").as_deref(),
                Some(format!("Feature topic · {}", short_id(pushed)).as_str()),
                "the updated pins, not the old ones"
            );
            assert!(
                notice_of(window).is_none(),
                "the revision already updated to is not announced again"
            );
            assert_eq!(
                label_of(window, "proofread-update-summary").as_deref(),
                Some(summary.as_str()),
                "the same markers and notes"
            );
            assert!(
                window
                    .find_all_by_label(
                        "Modified: src/lib.rs, 3 findings, changed since your last read"
                    )
                    .iter()
                    .any(|row| row.visible())
            );
        })
        .expect("the reopened review");
    show_findings(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, cx| {
            window.render_frame(cx);
            let rows_after: Vec<_> = (1..=3)
                .map(|n| label_for(window, format!("proofread-finding-row/finding-{n}")))
                .collect();
            assert_eq!(
                rows_after, rows_before,
                "the same findings with the same flags"
            );
        })
        .expect("the draft");
}

#[gpui_kit::test]
fn an_update_neither_rewrites_nor_falsely_shows_the_reviewers_marks(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(
        cx,
        handle,
        "Renamed from moved-from.txt, no content change: moved.txt",
    );
    press(cx, handle, "r");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "r");
    let coverage_dir = data.dir.path().join("state").join("coverage");
    let marks_before: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(&coverage_dir)
        .expect("the marks were saved")
        .map(|entry| {
            let path = entry.expect("an entry").path();
            let bytes = std::fs::read(&path).expect("a marks file");
            (path, bytes)
        })
        .collect();
    assert_eq!(marks_before.len(), 1);

    push_to_topic(
        &fixture,
        &[
            ("src/lib.rs", LIB_PUSHED.as_bytes()),
            ("moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
        "Edit the library",
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice_of(window).is_some());
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "Modified: src/lib.rs, reviewed"),
            "before the update the file is shown as reviewed"
        );
    })
    .expect("before");
    press_key(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let rows = visible_labels(window);
        assert!(
            rows.iter()
                .any(|row| row.starts_with("Renamed from moved-from.txt")
                    && row.ends_with("reviewed")
                    && !row.contains("changed since")),
            "the file whose change is identical still shows its mark: {rows:#?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.starts_with("Modified: src/lib.rs")
                    && row.contains("changed since your last read")
                    && row.ends_with(
                        "needs another look: its final content changed since it was marked"
                    )),
            "the file that changed shows the existing earlier-change state, not Reviewed: {rows:#?}"
        );
    })
    .expect("after");
    let marks_after: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(&coverage_dir)
        .expect("the marks are still there")
        .map(|entry| {
            let path = entry.expect("an entry").path();
            let bytes = std::fs::read(&path).expect("a marks file");
            (path, bytes)
        })
        .collect();
    assert_eq!(
        marks_after, marks_before,
        "the update did not delete or rewrite a mark"
    );
}

fn write(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| window.input(words, cx))
        .expect("type");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn paste(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(words.to_owned()));
    press(cx, handle, "secondary-v");
}

mod composer {
    use super::*;

    pub(super) const MORE: &str = "fn alpha() {}\nfn beta() {}\n";

    fn selected(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
        cx.update_window(handle, |_, window, _| {
            label_of(window, "proofread-selected-line")
        })
        .expect("read the selection")
    }

    pub(super) fn reading(cx: &mut TestAppContext, data: &Data) -> (AnyWindowHandle, Fixture) {
        let (handle, fixture) = reading_with(cx, data, ("src/more.rs", MORE.as_bytes()));
        open_file(cx, handle, "Modified: src/lib.rs");
        press(cx, handle, "enter");
        (handle, fixture)
    }

    pub(super) fn reading_with(
        cx: &mut TestAppContext,
        data: &Data,
        extra: (&str, &[u8]),
    ) -> (AnyWindowHandle, Fixture) {
        let fixture = fixture();
        push_to_topic(
            &fixture,
            &[
                ("src/lib.rs", LIB_AFTER.as_bytes()),
                ("moved.txt", b"same words\n"),
                ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
                extra,
            ],
            "Add a second file",
        );
        let handle = data.open(cx);
        review_topic(cx, handle, &fixture);
        (handle, fixture)
    }

    /// A file of 300 lines, all added, in the review: a diff longer than the
    /// window, whose rows are drawn only while they are on screen.
    pub(super) fn long_file() -> String {
        (1..=300).map(|n| format!("fn line_{n}() {{}}\n")).collect()
    }

    #[gpui_kit::test]
    fn up_and_down_move_the_selected_line_through_removed_lines_and_into_the_next_file(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        assert_eq!(selected(cx, handle), None, "nothing is selected yet");
        press(cx, handle, "down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 3 of src/lib.rs (modified side)")
        );
        press(cx, handle, "down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 4 of src/lib.rs (modified side)")
        );
        press(cx, handle, "up");
        press(cx, handle, "up");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 3 of src/lib.rs (original side)"),
            "the removed line can be reached"
        );
        press(cx, handle, "up");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 2 of src/lib.rs (modified side)")
        );

        press(cx, handle, "shift-down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: from line 2 (modified side) to line 3 (original side) of src/lib.rs")
        );
        press(cx, handle, "shift-down");
        press(cx, handle, "shift-down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: from line 2 (modified side) to line 4 (modified side) of src/lib.rs")
        );
        press(cx, handle, "shift-up");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: from line 2 (modified side) to line 3 (modified side) of src/lib.rs")
        );
        press(cx, handle, "down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 4 of src/lib.rs (modified side)")
        );

        for _ in 0..2 {
            press(cx, handle, "down");
        }
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 6 of src/lib.rs (modified side)")
        );
        press(cx, handle, "shift-down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 6 of src/lib.rs (modified side)"),
            "a run does not leave its file"
        );
        press(cx, handle, "down");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 1 of src/more.rs (modified side)")
        );
        press(cx, handle, "up");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 6 of src/lib.rs (modified side)"),
            "and back into the one before"
        );
    }

    #[gpui_kit::test]
    fn c_opens_the_composer_under_the_line_and_ctrl_enter_saves_the_finding_there(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_some());
            assert!(
                finding_input(window).is_some_and(|input| input.focused() == Some(true)),
                "the keyboard is in the words"
            );
            assert_eq!(
                label_of(window, "proofread-composer-scope-line").as_deref(),
                Some("Line 3"),
                "the switch names the actual line"
            );
            assert_eq!(
                label_of(window, "proofread-selected-line").as_deref(),
                Some("Selected: line 3 of src/lib.rs (modified side)")
            );
            assert!(
                sees(window, "fn three() -> u8 { 3 }")
                    || sees_part(window, "fn three() -> u8 { 3 }"),
                "the code is still on screen"
            );
        })
        .expect("the composer is open");
        cx.update_window(handle, |_, window, cx| {
            window.input("Why does this return a number?", cx);
            window.press("secondary-enter", cx);
        })
        .expect("write and save");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                "Your finding on line 3 of src/lib.rs (modified side): Why does this return a number?",
            ) && window.try_find("proofread-composer").is_none()
        });
    }

    #[gpui_kit::test]
    fn a_finding_on_a_run_names_its_lines_and_clicking_a_line_number_selects_either_side(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let number = window
                .find_all_by_label("Select Original line 3")
                .into_iter()
                .find(|number| number.visible())
                .expect("a number for the removed line");
            click_element(window, &number, cx);
        })
        .expect("click the original number");
        cx.run_until_parked();
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 3 of src/lib.rs (original side)")
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let number = window
                .find_all_by_label("Select Modified line 3")
                .into_iter()
                .find(|number| number.visible())
                .expect("a number for the added line");
            click_element(window, &number, cx);
        })
        .expect("click the modified number");
        cx.run_until_parked();
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 3 of src/lib.rs (modified side)")
        );

        press(cx, handle, "shift-down");
        press(cx, handle, "shift-down");
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-composer-scope-line").as_deref(),
                Some("Lines 3\u{2013}5")
            );
        })
        .expect("the composer names the run");
        write(cx, handle, "About the run");
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                "Your finding on lines 3\u{2013}5 of src/lib.rs (modified side): About the run",
            )
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                sees(window, "Your finding on lines 3\u{2013}5"),
                "the card says which lines it is about: {:?}",
                visible_labels(window)
            );
        })
        .expect("read the card");
        press(cx, handle, "up");
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-composer-place").as_deref(),
                Some("lines 3\u{2013}5 of src/lib.rs (modified side)"),
                "it is edited from any of its lines"
            );
        })
        .expect("the finding is edited");
    }

    fn drag_numbers(cx: &mut TestAppContext, handle: AnyWindowHandle, from: &str, to: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let [from, to] = [from, to].map(|label| {
                window
                    .find_all_by_label(label)
                    .into_iter()
                    .find(|number| number.visible())
                    .unwrap_or_else(|| panic!("{label} is on screen"))
                    .bounds()
                    .center()
            });
            window.drag(from, to, cx);
        })
        .expect("drag over the line numbers");
        cx.run_until_parked();
    }

    fn scope_line(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            label_of(window, "proofread-composer-scope-line")
        })
        .expect("read the composer")
    }

    #[gpui_kit::test]
    fn lines_dragged_over_are_written_on_together_and_their_words_wait_for_them(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        // Upwards, so that the drag ends on the first of them.
        drag_numbers(
            cx,
            handle,
            "Select Modified line 5",
            "Select Modified line 3",
        );
        press(cx, handle, "c");
        assert_eq!(scope_line(cx, handle).as_deref(), Some("Lines 3\u{2013}5"));
        write(cx, handle, "half a thought");
        press(cx, handle, "escape");

        click_label(cx, handle, "Select Modified line 4");
        press(cx, handle, "c");
        assert_eq!(scope_line(cx, handle).as_deref(), Some("Line 4"));
        press(cx, handle, "escape");

        // The marker of what waits is on the last line of the run.
        click_label(cx, handle, "Select Modified line 5");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 5 of src/lib.rs (modified side). A draft finding is waiting here")
        );
        press(cx, handle, "c");
        assert_eq!(scope_line(cx, handle).as_deref(), Some("Lines 3\u{2013}5"));
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some("half a thought".to_owned())
            );
        })
        .expect("read the field");
    }

    #[gpui_kit::test]
    fn a_drag_across_both_sides_is_written_on_the_side_that_has_the_lines(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        // Two unchanged lines and the removed one: all are on the original side.
        drag_numbers(
            cx,
            handle,
            "Select Modified line 1",
            "Select Original line 3",
        );
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: from line 1 (original side) to line 3 (original side) of src/lib.rs")
        );
        press(cx, handle, "escape");

        // The removed line and the added ones have no side in common.
        drag_numbers(
            cx,
            handle,
            "Select Original line 3",
            "Select Modified line 4",
        );
        press(cx, handle, "c");
        assert_eq!(scope_line(cx, handle).as_deref(), Some("Lines 3\u{2013}4"));
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: from line 3 (modified side) to line 4 (modified side) of src/lib.rs"),
            "the selection shows which of the lines the finding is on"
        );
    }

    #[gpui_kit::test]
    fn a_removed_line_offers_no_suggestion(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        click_label(cx, handle, "Select Original line 3");
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-composer-suggest-change")
                    .is_none(),
                "a removed line has no new-side text to suggest"
            );
        })
        .expect("look for the button");
        support::run_command_via(cx, handle, "suggest change");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some(String::new()),
                "the command does nothing there"
            );
        })
        .expect("read the field");
    }

    #[gpui_kit::test]
    fn the_suggest_change_command_copies_every_line_the_finding_is_posted_on(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        click_label(cx, handle, "Select Modified line 3");
        press(cx, handle, "shift-down");
        press(cx, handle, "c");
        support::run_command_via(cx, handle, "suggest change");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some(fenced("fn three() -> u8 { 3 }\nfn four() {}")),
                "the whole run is copied"
            );
        })
        .expect("read the field");
        write(cx, handle, " ");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some(fenced("fn three() -> u8 { 3 }\nfn four() {} ")),
                "the cursor stands at the end of the copied lines"
            );
        })
        .expect("read the field");
    }

    #[gpui_kit::test]
    fn a_suggestion_in_the_middle_of_text_closes_on_its_own_line(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        click_label(cx, handle, "Select Modified line 3");
        press(cx, handle, "c");
        write(cx, handle, "ab");
        press(cx, handle, "left");
        support::run_command_via(cx, handle, "suggest change");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some(format!("a\n{}\nb", fenced("fn three() -> u8 { 3 }"))),
                "the block stands on its own lines, the text after it kept"
            );
        })
        .expect("read the field");
    }

    /// Press and let go `count` times on the code of the line reading `text`, as
    /// one, two or three clicks in a row: past the add control that the line
    /// shows over its start while the pointer is on it.
    fn click_code(window: &mut Window, text: &str, count: usize, cx: &mut gpui_kit::App) {
        use gpui_kit::InputEvent as _;
        window.render_frame(cx);
        let code = support::find_all_by_name(window, text)
            .into_iter()
            .find(|line| line.visible())
            .unwrap_or_else(|| panic!("the line `{text}` is on screen"))
            .bounds();
        let position = gpui_kit::point(code.left() + gpui_kit::px(40.), code.center().y);
        window.pointer_move(position, None, cx);
        for click_count in 1..=count {
            window.dispatch_event(
                gpui_kit::MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            window.dispatch_event(
                gpui_kit::MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
        }
    }

    #[gpui_kit::test]
    fn c_writes_on_the_line_whose_code_was_clicked(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.update_window(handle, |_, window, cx| {
            click_code(window, "fn five() {}", 1, cx);
        })
        .expect("click the code of a line");
        assert_eq!(
            selected(cx, handle).as_deref(),
            Some("Selected: line 5 of src/lib.rs (modified side)"),
            "a click on the code selects its line"
        );
        press(cx, handle, "c");
        assert_eq!(
            suggestion_of(cx, handle),
            Some(fenced("fn five() {}")),
            "and the finding is written there, not on the change's first line"
        );
    }

    #[gpui_kit::test]
    fn the_files_heading_offers_a_finding_on_the_lines_selected_in_it(cx: &mut TestAppContext) {
        let settle = |cx: &mut TestAppContext, handle: AnyWindowHandle| {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        };
        const OFFER: &str = "proofread-write-on-selection/src/lib.rs";
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.update_window(handle, |_, window, cx| {
            assert!(window.try_find(OFFER).is_none(), "nothing is selected");
            click_code(window, "fn five() {}", 1, cx);
        })
        .expect("select a line");
        settle(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, OFFER).as_deref(),
                Some("Finding on line 5")
            );
        })
        .expect("the offer names the line");
        press(cx, handle, "shift-up");
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                label_of(window, OFFER).as_deref(),
                Some("Finding on lines 4\u{2013}5")
            );
            window.click(OFFER, cx);
        })
        .expect("the offer follows the selection");
        settle(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_some());
            assert!(
                window.try_find(OFFER).is_none(),
                "one finding is written at a time"
            );
        })
        .expect("the finding is being written");
    }

    #[gpui_kit::test]
    fn a_double_click_on_a_word_selects_the_word_to_copy_not_its_line(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.update_window(handle, |_, window, cx| {
            click_code(window, "fn five() {}", 2, cx);
            window.press("secondary-c", cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some("five".to_owned())
            );
        })
        .expect("double-click a word and copy it");
    }

    #[gpui_kit::test]
    fn shift_c_writes_on_the_file_and_the_menu_writes_on_the_whole_change(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        let position = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, _| support::change_indicator(window))
                .expect("the change indicator")
        };
        let before = position(cx);
        press(cx, handle, "shift-c");
        assert_eq!(
            position(cx),
            before,
            "writing on the file does not move the reader"
        );
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_some());
            assert_eq!(
                window
                    .try_find("proofread-composer-scope-file")
                    .and_then(|segment| segment.checked()),
                Some(true),
                "the file is what the finding is about"
            );
        })
        .expect("the file composer");
        write(cx, handle, "About the file");
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(window, "Your finding on file src/lib.rs: About the file")
        });

        support::write_finding_on(cx, handle, 2);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window
                    .try_find("proofread-composer-scope-change")
                    .and_then(|segment| segment.checked()),
                Some(true)
            );
        })
        .expect("the whole-change composer");
        write(cx, handle, "About everything");
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                "Your finding on the whole comparison: About everything",
            ) && window.try_find("proofread-composer").is_none()
        });
    }

    #[gpui_kit::test]
    fn the_scope_switch_moves_the_typed_text_with_it(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "A thought that grew");
        for (segment, place) in [
            ("proofread-composer-scope-file", "file"),
            ("proofread-composer-scope-change", "change"),
            ("proofread-composer-scope-line", "line"),
        ] {
            click(cx, handle, segment);
            cx.update_window(handle, |_, window, _| {
                assert_eq!(
                    input_of(window).as_deref(),
                    Some("A thought that grew"),
                    "the text is still there on the {place}"
                );
                assert_eq!(
                    window.try_find(segment).and_then(|s| s.checked()),
                    Some(true)
                );
                assert!(
                    finding_input(window).is_some_and(|input| input.focused() == Some(true)),
                    "the keyboard is in the words on the {place}"
                );
            })
            .expect("switch the scope");
        }
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                "Your finding on line 3 of src/lib.rs (modified side): A thought that grew",
            )
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                !sees_part(window, "Your finding on file"),
                "only one finding was written"
            );
        })
        .expect("one finding");
    }

    fn input_of(window: &Window) -> Option<String> {
        finding_input(window).and_then(|input| input.value().map(str::to_owned))
    }

    #[gpui_kit::test]
    fn escape_closes_the_composer_and_keeps_the_text_where_it_was_written(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "Half a thought");
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none(), "closed");
            assert!(
                sees_part(window, "A draft finding is waiting"),
                "the place says that a draft is waiting"
            );
        })
        .expect("closed");
        assert!(
            data.drafts().len() == 1,
            "the words reached this device, though no finding was saved"
        );
        press(cx, handle, "down");
        cx.update_window(handle, |_, window, _| {
            assert!(
                sees(
                    window,
                    "A draft finding is waiting on line 3 of src/lib.rs (modified side)"
                ),
                "{:?}",
                visible_labels(window)
            );
        })
        .expect("the marker");
        press(cx, handle, "up");
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some("Half a thought"));
        })
        .expect("offered again");
        write(cx, handle, ", finished");
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                "Your finding on line 3 of src/lib.rs (modified side): Half a thought, finished",
            ) && !sees_part(window, "A draft finding is waiting")
        });
    }

    fn continue_a_list(first: &str, second: &str, saved: &str, cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, first);
        press(cx, handle, "enter");
        write(cx, handle, second);
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            sees(
                window,
                &format!("Your finding on line 3 of src/lib.rs (modified side): {saved}"),
            )
        });
    }

    #[gpui_kit::test]
    fn the_text_field_grows_with_what_is_written(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "one");
        let height = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, _| {
                finding_input(window)
                    .expect("the field")
                    .bounds()
                    .size
                    .height
            })
            .expect("measure")
        };
        let short = height(cx);
        write(cx, handle, "\n2\n3\n4\n5\n6\n7\n8\n9\n10");
        let tall = height(cx);
        assert!(
            tall > short,
            "{tall:?} after ten lines, {short:?} after one"
        );
    }

    #[gpui_kit::test]
    fn markdown_is_styled_in_the_field_as_it_is_typed(cx: &mut TestAppContext) {
        use gpui_kit::component::ActiveTheme as _;

        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "**bold** `code` [a link](https://example.com)");
        cx.update_window(handle, |_, window, cx| {
            let area = finding_input(window).expect("the field").bounds();
            let scale = window.scale_factor();
            let inside = |bounds: gpui_kit::Bounds<gpui_kit::ScaledPixels>| {
                let (left, top) = (bounds.left().0 / scale, bounds.top().0 / scale);
                left >= f32::from(area.left())
                    && left <= f32::from(area.right())
                    && top >= f32::from(area.top())
                    && top <= f32::from(area.bottom())
            };
            let underlines = window.painted_underlines();
            let underlined = underlines.iter().filter(|line| inside(line.bounds));
            assert_eq!(underlined.count(), 1, "the link's words are underlined");
            let tint = cx.theme().foreground.opacity(proofread_theme::CODE_TINT);
            let quads = window.painted_quads();
            let tinted = quads
                .iter()
                .filter(|quad| inside(quad.bounds) && quad.background.as_solid() == Some(tint));
            assert!(tinted.count() > 0, "the code is tinted");
        })
        .expect("the composer");
    }

    #[gpui_kit::test]
    fn enter_on_a_bullet_item_starts_the_next_item(cx: &mut TestAppContext) {
        continue_a_list("- one", "two", "- one\n- two", cx);
    }

    #[gpui_kit::test]
    fn enter_on_a_numbered_item_starts_the_next_number(cx: &mut TestAppContext) {
        continue_a_list("1. a", "b", "1. a\n2. b", cx);
    }

    #[gpui_kit::test]
    fn a_continued_list_is_kept_when_escape_closes_the_composer(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "- one");
        press(cx, handle, "enter");
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none(), "closed");
        })
        .expect("closed");
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some("- one\n- "));
        })
        .expect("offered again");
    }

    /// The composer's text after typing `typed`, pressing each key of `keys`
    /// in turn, and typing `after`.
    fn text_after(typed: &str, keys: &[&str], after: &str, cx: &mut TestAppContext) -> String {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, typed);
        for key in keys {
            press(cx, handle, key);
        }
        write(cx, handle, after);
        cx.update_window(handle, |_, window, _| input_of(window))
            .expect("the composer")
            .expect("its text")
    }

    #[gpui_kit::test]
    fn enter_on_an_empty_item_ends_the_list(cx: &mut TestAppContext) {
        assert_eq!(text_after("- one", &["enter", "enter"], "", cx), "- one\n");
    }

    #[gpui_kit::test]
    fn shift_enter_on_a_list_line_adds_no_marker(cx: &mut TestAppContext) {
        assert_eq!(
            text_after("- one", &["shift-enter"], "two", cx),
            "- one\ntwo"
        );
    }

    #[gpui_kit::test]
    fn tab_on_a_list_line_indents_it_and_shift_tab_outdents_it(cx: &mut TestAppContext) {
        assert_eq!(text_after("- b", &["tab"], "", cx), "  - b");
        assert_eq!(text_after("- b", &["tab", "shift-tab"], "", cx), "- b");
    }

    const WORD_SELECTED: [&str; 4] = ["shift-left"; 4];

    #[gpui_kit::test]
    fn ctrl_b_wraps_the_selected_word_in_bold_and_again_takes_it_off(cx: &mut TestAppContext) {
        assert_eq!(
            text_after(
                "a word",
                &[WORD_SELECTED.as_slice(), &["secondary-b"]].concat(),
                "",
                cx
            ),
            "a **word**"
        );
        assert_eq!(
            text_after(
                "a word",
                &[WORD_SELECTED.as_slice(), &["secondary-b", "secondary-b"]].concat(),
                "",
                cx
            ),
            "a word"
        );
    }

    #[gpui_kit::test]
    fn ctrl_i_and_ctrl_e_wrap_the_selected_word_in_italics_and_code(cx: &mut TestAppContext) {
        assert_eq!(
            text_after(
                "a word",
                &[WORD_SELECTED.as_slice(), &["secondary-i"]].concat(),
                "",
                cx
            ),
            "a _word_"
        );
        assert_eq!(
            text_after(
                "a word",
                &[WORD_SELECTED.as_slice(), &["secondary-e"]].concat(),
                "",
                cx
            ),
            "a `word`"
        );
    }

    #[gpui_kit::test]
    fn ctrl_b_with_no_selection_wraps_the_word_at_the_cursor(cx: &mut TestAppContext) {
        assert_eq!(text_after("a word", &["secondary-b"], "", cx), "a **word**");
    }

    #[gpui_kit::test]
    fn pasting_a_url_over_a_selection_makes_it_a_link_and_over_none_inserts_it(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                "https://example.com".into(),
            ))
        });
        assert_eq!(
            text_after(
                "a word",
                &[WORD_SELECTED.as_slice(), &["secondary-v"]].concat(),
                "",
                cx
            ),
            "a [word](https://example.com)"
        );
        assert_eq!(
            text_after("a word", &["secondary-v"], "", cx),
            "a wordhttps://example.com"
        );
    }

    #[gpui_kit::test]
    fn tab_off_a_list_line_still_leaves_the_field(cx: &mut TestAppContext) {
        assert_eq!(text_after("b", &["tab"], "", cx), "b");
    }

    #[gpui_kit::test]
    fn undo_after_a_continuation_restores_the_text_before_enter(cx: &mut TestAppContext) {
        assert_eq!(
            text_after("- one", &["enter", "secondary-z"], "", cx),
            "- one"
        );
    }

    #[gpui_kit::test]
    fn a_numbered_list_is_renumbered_after_an_inserted_item(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "1. a\n2. b\n3. c");
        for _ in 0..2 {
            press(cx, handle, "up");
        }
        press(cx, handle, "end");
        press(cx, handle, "enter");
        write(cx, handle, "x");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some("1. a\n2. x\n3. b\n4. c"));
        })
        .expect("the composer");
    }

    #[gpui_kit::test]
    fn a_failed_save_keeps_the_editor_and_retries_the_finding_once(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "A paused thought");
        press(cx, handle, "escape");
        press(cx, handle, "c");
        let main = data.drafts().pop().expect("the saved draft");
        let backup = data.dir.path().join("previous-draft");
        std::fs::rename(&main, &backup).unwrap();
        std::fs::create_dir(&main).unwrap();
        press(cx, handle, "secondary-enter");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some("A paused thought"));
            assert!(
                label_of(window, "proofread-composer-problem")
                    .is_some_and(|words| words.contains("Could not finish saving"))
            );
            assert!(finding_input(window).is_some_and(|input| input.focused() == Some(true)));
        })
        .expect("still writing");
        std::fs::remove_dir(&main).unwrap();
        std::fs::rename(backup, &main).unwrap();
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-composer").is_none()
                && sees_part(
                    window,
                    "Your finding on line 3 of src/lib.rs (modified side): A paused thought",
                )
        });
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(main).unwrap()).unwrap();
        assert_eq!(saved["findings"].as_array().unwrap().len(), 1);
    }

    #[gpui_kit::test]
    fn what_was_kept_survives_a_restart_and_only_discard_removes_it(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, fixture) = reading(cx, &data);
        press(cx, handle, "shift-c");
        write(cx, handle, "About the file, unfinished");
        press(cx, handle, "escape");
        support::write_finding_on(cx, handle, 2);
        write(cx, handle, "About everything, unfinished");
        press(cx, handle, "escape");

        let mut restarted = cx.new_app();
        let reopened = data.open(&mut restarted);
        settle_until(&mut restarted, reopened, |window, _| {
            support::can_compare(window)
        });
        compare(&mut restarted, reopened, "main", "topic");
        open_file(&mut restarted, reopened, "Modified: src/lib.rs");
        let cx = &mut restarted;
        cx.update_window(reopened, |_, window, _| {
            assert!(
                sees(window, "A draft finding on the whole change is waiting"),
                "the whole change says it holds a draft"
            );
            assert!(
                sees(window, "A draft finding is waiting on src/lib.rs"),
                "so does the file"
            );
        })
        .expect("the places say so after a restart");
        press(cx, reopened, "enter");
        press(cx, reopened, "shift-c");
        cx.update_window(reopened, |_, window, _| {
            assert_eq!(
                input_of(window).as_deref(),
                Some("About the file, unfinished")
            );
        })
        .expect("offered after a restart");
        // A window tall enough to show the whole composer.
        cx.simulate_window_resize(
            reopened,
            gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
        );
        settle_until(cx, reopened, |window, _| {
            window
                .try_find("proofread-composer-discard")
                .is_some_and(|discard| discard.visible())
        });
        click(cx, reopened, "proofread-composer-discard");

        cx.update_window(reopened, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none());
            assert!(
                !sees(window, "A draft finding is waiting on src/lib.rs"),
                "nothing waits on the file any more"
            );
            assert!(sees(
                window,
                "A draft finding on the whole change is waiting"
            ));
        })
        .expect("discarded");
        press(cx, reopened, "shift-c");
        cx.update_window(reopened, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some(""), "nothing is offered");
        })
        .expect("empty");
        drop(fixture);
    }

    #[gpui_kit::test]
    fn single_keys_type_letters_in_the_composer_and_run_no_command(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        let before = cx
            .update_window(handle, |_, window, _| {
                (
                    label_of(window, "proofread-file-indicator"),
                    support::change_indicator(window),
                    label_of(window, "proofread-selected-line")
                        .map(|words| words.split('.').next().unwrap_or_default().to_owned()),
                    support::is_chosen(window, "proofread-files-view-continuous"),
                    support::is_chosen(window, "proofread-diff-layout-unified"),
                    sees_part(window, " of 4 reviewed"),
                )
            })
            .expect("what is on screen");
        let words = "r u n p o v c s [ ] 1 2 3 C f e t, nothing else";
        write(cx, handle, words);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                input_of(window).as_deref(),
                Some(words),
                "every key is a letter in the composer"
            );
            assert!(
                window.try_find("proofread-picker").is_none(),
                "no dialog, picker or panel opened"
            );
            let after = (
                label_of(window, "proofread-file-indicator"),
                support::change_indicator(window),
                label_of(window, "proofread-selected-line")
                    .map(|words| words.split('.').next().unwrap_or_default().to_owned()),
                support::is_chosen(window, "proofread-files-view-continuous"),
                support::is_chosen(window, "proofread-diff-layout-unified"),
                sees_part(window, " of 4 reviewed"),
            );
            assert_eq!(
                after, before,
                "no file moved, nothing was marked or switched"
            );
            assert!(finding_input(window).is_some_and(|input| input.focused() == Some(true)));
        })
        .expect("the composer holds the words");
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none());
        })
        .expect("closed");
    }

    #[gpui_kit::test]
    fn a_composer_keeps_its_words_and_the_keyboard_when_its_line_scrolls_away_and_back(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let long = long_file();
        let (handle, _fixture) = reading_with(cx, &data, ("src/big.rs", long.as_bytes()));
        open_file(cx, handle, "Added: src/big.rs");
        press(cx, handle, "enter");
        press(cx, handle, "c");
        write(cx, handle, "Before scrolling");
        let wheel = |cx: &mut TestAppContext, pixels: f32| {
            cx.update_window(handle, |_, window, cx| {
                window.scroll(
                    "diff-body",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-pixels),
                    )),
                    cx,
                );
            })
            .expect("scroll the diff");
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                    .expect("render");
            }
        };
        wheel(cx, 6000.);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-composer").is_none(),
                "the composer's line is far off screen"
            );
        })
        .expect("scrolled away");
        wheel(cx, -6000.);
        cx.update_window(handle, |_, window, cx| {
            let input = finding_input(window).expect("the composer is drawn again");
            assert_eq!(input.value(), Some("Before scrolling"), "its text is kept");
            assert_eq!(input.focused(), Some(true), "and the keyboard is in it");
            window.input(", and after", cx);
        })
        .expect("type after returning");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                input_of(window).as_deref(),
                Some("Before scrolling, and after")
            );
        })
        .expect("the text carries on");
    }

    #[gpui_kit::test]
    fn the_diff_scrolls_to_a_selected_line_only_when_it_is_not_on_screen(cx: &mut TestAppContext) {
        let data = Data::new();
        let long = long_file();
        let (handle, _fixture) = reading_with(cx, &data, ("src/big.rs", long.as_bytes()));
        open_file(cx, handle, "Added: src/big.rs");
        press(cx, handle, "enter");
        press(cx, handle, "down");
        let top = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, _| {
                window
                    .find_all_by_label("Collapse src/big.rs")
                    .into_iter()
                    .find(|header| !support::in_pinned_header(header.path()))
                    .map(|header| header.bounds().origin.y)
            })
            .expect("the header")
        };
        let at_first = top(cx);
        assert!(at_first.is_some(), "the file's header is on screen");
        for _ in 0..3 {
            press(cx, handle, "down");
        }
        assert_eq!(
            top(cx),
            at_first,
            "a line still on screen does not scroll the diff"
        );
        for _ in 0..80 {
            press(cx, handle, "down");
        }
        cx.update_window(handle, |_, window, _| {
            let marker = window
                .try_find("proofread-selected-line")
                .expect("the selected line is on screen");
            assert!(marker.visible(), "wholly inside the diff");
            assert_eq!(
                marker.label(),
                Some("Selected: line 84 of src/big.rs (modified side)")
            );
        })
        .expect("scrolled along");
        assert_ne!(top(cx), at_first, "the diff scrolled to keep up");
    }

    #[gpui_kit::test]
    fn a_review_update_waits_while_a_composer_is_open_and_goes_ahead_once_it_is_closed(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "Half a thought");
        let pinned = cx
            .update_window(handle, |_, window, _| {
                support::pinned_side(window, "Feature")
            })
            .expect("the pinned feature");
        let mut files = TOPIC_FILES.to_vec();
        files[0] = ("src/lib.rs", b"changed by someone else\n");
        push_to_topic(&fixture, &files, "A newer commit");
        tick(cx, handle);
        settle_until(cx, handle, |window, _| notice_of(window).is_some());

        press(cx, handle, "secondary-shift-u");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                notice_of(window).as_deref(),
                Some(
                    "Close the finding you are writing before updating the review. Esc keeps \
                     what you typed: nothing is lost."
                ),
                "the update says why it waits"
            );
            assert_eq!(support::pinned_side(window, "Feature"), pinned);
            assert_eq!(input_of(window).as_deref(), Some("Half a thought"));
        })
        .expect("the update waited");

        press(cx, handle, "escape");
        press(cx, handle, "secondary-shift-u");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-update-summary").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_ne!(support::pinned_side(window, "Feature"), pinned);
        })
        .expect("updated");
        let text = data.kept_beside(&data.drafts()[0]);
        assert!(
            text.contains("Half a thought"),
            "the words are still kept with the draft after the update"
        );
    }

    fn still_reading_the_branch(window: &Window) -> bool {
        window.try_find("proofread-branch-title").is_some()
    }

    #[gpui_kit::test]
    fn a_failed_flush_keeps_the_review_and_its_editor_and_the_next_attempt_carries_the_words(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "An earlier thought");
        press(cx, handle, "escape");
        press(cx, handle, "c");
        write(cx, handle, ", and a newer one");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                input_of(window).as_deref(),
                Some("An earlier thought, and a newer one")
            );
        })
        .expect("the new text");

        // The device refuses the write, as a full or vanished disk does.
        let main = data.drafts().pop().expect("the saved draft");
        let backup = data.dir.path().join("previous-draft");
        std::fs::rename(&main, &backup).unwrap();
        std::fs::create_dir(&main).unwrap();

        click(cx, handle, "proofread-titlebar-repository");
        cx.update_window(handle, |_, window, _| {
            assert!(
                still_reading_the_branch(window),
                "the review on screen stayed, because the words did not reach the draft"
            );
            assert_eq!(
                input_of(window).as_deref(),
                Some("An earlier thought, and a newer one"),
                "the editor holds the exact text that was typed, not the older value"
            );
            assert!(
                label_of(window, "proofread-composer-problem")
                    .is_some_and(|words| words.contains("Could not finish saving")),
                "the editor says the words could not be saved: {:?}",
                label_of(window, "proofread-composer-problem")
            );
            assert!(
                finding_input(window).is_some_and(|input| input.focused() == Some(true)),
                "the keyboard stayed with the words"
            );
        })
        .expect("the original review, editor and focus");

        std::fs::remove_dir(&main).unwrap();
        std::fs::rename(&backup, &main).unwrap();
        click(cx, handle, "proofread-titlebar-repository");
        settle_until(cx, handle, |window, _| !still_reading_the_branch(window));
        let kept = data.kept_beside(&main);
        assert!(
            kept.contains("An earlier thought, and a newer one"),
            "the retried navigation carried the newest words: {kept}"
        );

        click(cx, handle, "proofread-titlebar-review");
        settle_until(cx, handle, |window, _| still_reading_the_branch(window));
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                input_of(window).as_deref(),
                Some("An earlier thought, and a newer one")
            );
        })
        .expect("the kept words");
    }

    #[gpui_kit::test]
    fn words_too_long_for_a_finding_stop_the_navigation_and_keep_the_exact_input(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "an earlier valid thought");
        press(cx, handle, "escape");
        press(cx, handle, "c");
        let long = "x".repeat(proofread_review::MAX_FINDING_CHARS + 1);
        paste(cx, handle, &long);
        // The editor offered the earlier value, so the exact input is both.
        let typed = format!("an earlier valid thought{long}");

        click(cx, handle, "proofread-titlebar-repository");
        cx.update_window(handle, |_, window, _| {
            assert!(
                still_reading_the_branch(window),
                "words that cannot become a finding do not leave the review"
            );
            assert_eq!(
                input_of(window).as_deref(),
                Some(typed.as_str()),
                "the exact input is still there"
            );
            assert!(
                label_of(window, "proofread-composer-problem")
                    .is_some_and(|words| words.contains("too long")),
                "the editor says why: {:?}",
                label_of(window, "proofread-composer-problem")
            );
            assert!(
                finding_input(window).is_some_and(|input| input.focused() == Some(true)),
                "the keyboard stayed with the words"
            );
        })
        .expect("the overlong editor");
        let kept = data.kept_beside(&data.drafts()[0]);
        assert!(
            kept.contains("an earlier valid thought") && !kept.contains("xxxx"),
            "the older valid value was not flushed in place of what was typed: {kept}"
        );
    }

    #[gpui_kit::test]
    fn words_too_long_for_a_finding_are_still_kept_when_pausing(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        let long = "x".repeat(proofread_review::MAX_FINDING_CHARS + 1);
        paste(cx, handle, &long);
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-composer").is_none(),
                "Esc paused the words instead of refusing to close"
            );
        })
        .expect("paused");
        press(cx, handle, "c");
        settle_until(cx, handle, |window, _| {
            input_of(window).is_some_and(|words| words == long)
        });
    }

    #[gpui_kit::test]
    fn a_later_save_clears_what_a_failed_one_said(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "An earlier thought");
        press(cx, handle, "escape");

        // The device refuses the write, as a full or vanished disk does.
        let main = data.drafts().pop().expect("the saved draft");
        let backup = data.dir.path().join("previous-draft");
        std::fs::rename(&main, &backup).unwrap();
        std::fs::create_dir(&main).unwrap();
        press(cx, handle, "c");
        write(cx, handle, ", and a newer one");
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(
                label_of(window, "proofread-finding-notice")
                    .is_some_and(|words| words.contains("could not be saved")),
                "the failed write is said out loud: {:?}",
                label_of(window, "proofread-finding-notice")
            );
        })
        .expect("the failed pause");

        std::fs::remove_dir(&main).unwrap();
        std::fs::rename(&backup, &main).unwrap();
        press(cx, handle, "escape");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-composer").is_none()
                && label_of(window, "proofread-finding-notice").is_none()
        });
        let kept = data.kept_beside(&main);
        assert!(
            kept.contains("An earlier thought, and a newer one"),
            "the words reached the draft: {kept}"
        );
    }

    #[gpui_kit::test]
    fn words_alone_do_not_stop_leaving_a_host_with_no_store(cx: &mut TestAppContext) {
        let data = Data::new();
        let fixture = fixture();
        let sources = ExtensionSources::at(
            data.dir.path().join("plugins"),
            data.dir.path().join("data"),
        );
        cx.update(proofread::init);
        let (handle, _view) = support::open_app(cx, support::Entry::NoStateDirectory(sources));
        review_topic(cx, handle, &fixture);
        open_file(cx, handle, "Modified: src/lib.rs");
        press(cx, handle, "enter");
        press(cx, handle, "c");
        write(cx, handle, "A thought on a host that keeps nothing");

        click(cx, handle, "proofread-titlebar-repository");
        settle_until(cx, handle, |window, _| !still_reading_the_branch(window));
        cx.update_window(handle, |_, window, _| {
            assert!(
                label_of(window, "proofread-commit-subject").is_some(),
                "the repository's own commit is shown"
            );
        })
        .expect("the repository");
    }

    #[gpui_kit::test]
    fn leaving_the_review_with_a_composer_open_keeps_its_words_with_the_draft(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        press(cx, handle, "c");
        write(cx, handle, "Half a thought");
        assert!(data.drafts().is_empty(), "nothing is on disk while typing");
        support::run_command_via(cx, handle, "back to the repository");
        cx.run_until_parked();
        let drafts = data.drafts();
        assert_eq!(drafts.len(), 1, "the words reached the review's draft");
        let text = data.kept_beside(&drafts[0]);
        assert!(text.contains("Half a thought"), "{text}");
    }

    #[gpui_kit::test]
    fn tab_leaves_the_text_to_discard_and_shift_tab_comes_back_and_enter_discards(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1260.), gpui_kit::px(1400.)),
        );
        press(cx, handle, "c");
        write(cx, handle, "Words to throw away");
        press(cx, handle, "tab");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some("Words to throw away"));
            assert_ne!(
                finding_input(window).and_then(|input| input.focused()),
                Some(true),
                "the keyboard left the text"
            );
        })
        .expect("after tab");
        press(cx, handle, "shift-tab");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.focused()),
                Some(true),
                "Shift+Tab returns to the text"
            );
        })
        .expect("after shift-tab");
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-composer-discard")
        })
        .expect("tab to discard");
        press(cx, handle, "enter");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none(), "closed");
            assert!(
                !sees_part(window, "A draft finding is waiting"),
                "the kept text is gone"
            );
        })
        .expect("discarded");
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(input_of(window).as_deref(), Some(""), "nothing is offered");
        })
        .expect("empty");
    }
}

mod cards {
    use super::composer::{MORE, reading, reading_with};
    use super::*;

    fn name_of(window: &Window, id: &str) -> Option<String> {
        window
            .try_find(id.to_owned())
            .filter(|element| element.visible())
            .and_then(|element| element.label().map(str::to_owned))
    }

    fn focused_id(window: &Window) -> Option<String> {
        [
            Role::Button,
            Role::CheckBox,
            Role::TextInput,
            Role::MultilineTextInput,
            Role::ListItem,
            Role::Group,
        ]
        .into_iter()
        .flat_map(|role| window.find_all_by_role(role))
        .find(|element| element.focused() == Some(true))
        .and_then(|element| element.path().last().map(ToString::to_string))
    }

    fn write_on(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
        press(cx, handle, key);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, words);
        press(cx, handle, "secondary-enter");
    }

    fn tall(cx: &mut TestAppContext, data: &Data) -> AnyWindowHandle {
        let (handle, _fixture) = reading(cx, data);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        settle_until(cx, handle, |_, _| true);
        handle
    }

    #[gpui_kit::test]
    fn a_line_findings_card_hangs_under_its_line_and_says_whose_and_where_it_stands(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "Why does this return a number?");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let card = window.find("proofread-finding/finding-1").bounds();
            let at = |label: &str| {
                support::find_all_by_name(window, label)
                    .into_iter()
                    .find(|element| element.visible())
                    .unwrap_or_else(|| panic!("a visible {label}"))
                    .bounds()
            };
            let (line, next) = (at("Select Modified line 3"), at("Select Modified line 4"));
            assert!(
                card.top() >= line.bottom() - gpui_kit::px(2.)
                    && card.bottom() <= next.top() + gpui_kit::px(2.),
                "the card is between its line and the next: {line:?} {card:?} {next:?}"
            );
            assert_eq!(
                name_of(window, "proofread-finding-whose/finding-1").as_deref(),
                Some("Your finding")
            );
            assert_eq!(
                name_of(window, "proofread-finding-stands/finding-1").as_deref(),
                Some("Not sent")
            );
            assert_eq!(
                name_of(window, "proofread-finding-words/finding-1").as_deref(),
                Some("Why does this return a number?")
            );
            let mut controls: Vec<String> = window
                .find_all_by_role(Role::Button)
                .into_iter()
                .filter(|button| {
                    let at = button.bounds();
                    button.visible()
                        && at.top() >= card.top()
                        && at.bottom() <= card.bottom()
                        && at.left() >= card.left()
                })
                .filter_map(|button| button.label().map(str::to_owned))
                .collect();
            controls.sort();
            assert_eq!(
                controls,
                ["Edit this finding", "More about this finding"],
                "{controls:?}"
            );
            let words: Vec<String> = ["whose", "stands", "words"]
                .iter()
                .filter_map(|part| name_of(window, &format!("proofread-finding-{part}/finding-1")))
                .chain(name_of(window, "proofread-finding/finding-1"))
                .collect();
            for text in &words {
                let lower = text.to_lowercase();
                assert!(
                    !lower.contains("private") && !lower.contains("on this device"),
                    "{text}"
                );
            }
        })
        .expect("the card");
    }

    #[gpui_kit::test]
    fn a_file_findings_card_hangs_under_the_files_header_in_both_scrolls(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        write_on(cx, handle, "shift-c", "About the library as a whole");
        for single in [false, true] {
            cx.update_window(handle, |_, window, cx| {
                if single {
                    support::read_single_file(window, cx);
                }
                window.render_frame(cx);
            })
            .expect("choose the scroll");
            settle_until(cx, handle, |window, _| {
                window.try_find("proofread-finding/finding-1").is_some()
            });
            cx.update_window(handle, |_, window, _| {
                let header = window.find("proofread-file-path/src/lib.rs").bounds();
                let card = window.find("proofread-finding/finding-1").bounds();
                assert!(
                    card.top() >= header.bottom() - gpui_kit::px(2.),
                    "single: {single}: {header:?} {card:?}"
                );
                if let Some(first) = window.try_find("Select Modified line 1".to_owned()) {
                    assert!(card.bottom() <= first.bounds().top() + gpui_kit::px(2.));
                }
                assert_eq!(
                    name_of(window, "proofread-finding-whose/finding-1").as_deref(),
                    Some("Your finding on the file")
                );
                assert!(
                    window.try_find("proofread-file-findings").is_none(),
                    "the strip above the diff is gone"
                );
            })
            .expect("the file's card");
        }
    }

    #[gpui_kit::test]
    fn a_whole_change_card_is_pinned_above_the_first_file_in_both_scrolls(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        support::write_finding_on(cx, handle, 2);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "Overall: a clear change.");
        press(cx, handle, "secondary-enter");
        for single in [false, true] {
            cx.update_window(handle, |_, window, cx| {
                if single {
                    support::read_single_file(window, cx);
                } else {
                    support::read_continuously(window, cx);
                }
                window.render_frame(cx);
            })
            .expect("choose the scroll");
            settle_until(cx, handle, |window, _| {
                window.try_find("proofread-finding/finding-1").is_some()
            });
            cx.update_window(handle, |_, window, _| {
                let card = window.find("proofread-finding/finding-1").bounds();
                let first_header = window
                    .find_all_by_role(Role::Label)
                    .into_iter()
                    .filter(|label| {
                        label.visible()
                            && label.path().last().is_some_and(|id| {
                                id.to_string().starts_with("proofread-file-path/")
                            })
                    })
                    .map(|label| label.bounds().top())
                    .min()
                    .expect("a file header");
                assert!(
                    card.bottom() <= first_header + gpui_kit::px(2.),
                    "single: {single}: {card:?} above {first_header:?}"
                );
                assert_eq!(
                    name_of(window, "proofread-finding-whose/finding-1").as_deref(),
                    Some("Your finding on the whole change")
                );
            })
            .expect("the pinned card");
        }
    }

    fn long_words() -> String {
        let paragraph = |n: usize| {
            format!(
                "Paragraph {n} says that the return type of this function should be a named \
                 type, because a bare number tells the caller nothing about its unit or its \
                 range, and every caller will have to read the body to find out."
            )
        };
        let mut words: Vec<String> = (1..=3).map(paragraph).collect();
        words.push("The very last words of the finding.".to_owned());
        words.join("\n\n")
    }

    fn words_are_in_full(cx: &mut TestAppContext, size: (f32, f32)) {
        let data = Data::new();
        let (handle, _fixture) = reading(cx, &data);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(size.0), gpui_kit::px(size.1)),
        );
        press(cx, handle, "down");
        press(cx, handle, "c");
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, &long_words());
        press(cx, handle, "secondary-enter");
        press(cx, handle, "]");
        press(cx, handle, "[");
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-finding-edit/finding-1");
        })
        .expect("reach the card");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let words = window.find("proofread-finding-words/finding-1");
            let card = window.find("proofread-finding/finding-1").bounds();
            let screen = window.viewport_size();
            assert!(words.visible(), "the words are on screen");
            assert!(
                words.bounds().bottom() <= card.bottom() && card.bottom() <= screen.height,
                "nothing is cut off: {:?} in {card:?} in {screen:?}",
                words.bounds()
            );
            assert!(
                words.bounds().size.height > gpui_kit::px(150.),
                "the words wrap over many lines: {:?}",
                words.bounds()
            );
            assert!(
                words
                    .label()
                    .is_some_and(|text| text.ends_with("The very last words of the finding.")),
                "the words are whole"
            );
        })
        .expect("the card holds every word");
    }

    #[gpui_kit::test]
    fn a_long_findings_words_are_shown_in_full_and_wrapped(cx: &mut TestAppContext) {
        words_are_in_full(cx, (1366., 1400.));
    }

    #[gpui_kit::test]
    fn a_long_findings_words_are_shown_in_full_in_a_narrow_main_area(cx: &mut TestAppContext) {
        words_are_in_full(cx, (760., 1000.));
    }

    #[gpui_kit::test]
    fn e_edits_the_finding_under_the_cursor_as_the_cards_edit_control_does(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "First words");
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some("First words".to_owned()),
                "e opens the finding under the cursor with its words"
            );
        })
        .expect("e edits");
        write(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert!(
                finding_input(window)
                    .and_then(|input| input.value().map(str::to_owned))
                    .is_some_and(|text| text.contains('e') && text.starts_with("First words")),
            );
        })
        .expect("typed");
        press(cx, handle, "escape");
        click(cx, handle, "proofread-finding-edit/finding-1");
        cx.update_window(handle, |_, window, _| {
            assert!(finding_input(window).is_some(), "Edit opens the composer");
        })
        .expect("edit");
    }

    #[gpui_kit::test]
    fn e_says_why_when_the_selected_line_has_no_finding_or_more_than_one(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert!(finding_input(window).is_none());
            assert!(
                label_of(window, "proofread-finding-notice")
                    .is_some_and(|text| text.starts_with("No line is selected")),
                "{:?}",
                label_of(window, "proofread-finding-notice")
            );
        })
        .expect("no line");
        press(cx, handle, "down");
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert!(finding_input(window).is_none());
            assert!(
                label_of(window, "proofread-finding-notice").is_some_and(
                    |text| text.starts_with("There is no finding on the selected line")
                ),
                "{:?}",
                label_of(window, "proofread-finding-notice")
            );
        })
        .expect("no finding on the line");
        write_on(cx, handle, "c", "One");
        write_on(cx, handle, "c", "Two");
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert!(finding_input(window).is_none(), "nothing is guessed");
            assert!(
                label_of(window, "proofread-finding-notice")
                    .is_some_and(|text| text.starts_with("2 findings are on the selected line")),
                "{:?}",
                label_of(window, "proofread-finding-notice")
            );
        })
        .expect("two findings on the line");
    }

    #[gpui_kit::test]
    fn a_reviewed_file_counts_its_findings_on_its_collapsed_header(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading_with(cx, &data, ("src/more.rs", MORE.as_bytes()));
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "enter");
        write_on(cx, handle, "shift-c", "About the file");
        press(cx, handle, "down");
        write_on(cx, handle, "c", "About a line");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finding/finding-2").is_some()
        });
        press(cx, handle, "r");
        // The rename, which has no text, follows the file in the tree and is at
        // the top now; go back to the collapsed header.
        press(cx, handle, "[");
        settle_until(cx, handle, |window, _| {
            name_of(window, "proofread-file-findings/src/more.rs").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                name_of(window, "proofread-file-findings/src/more.rs").as_deref(),
                Some("2 findings in this file, folded away with it")
            );
            assert!(window.try_find("proofread-finding/finding-1").is_none());
            assert!(window.try_find("proofread-finding/finding-2").is_none());
        })
        .expect("collapsed");
        press(cx, handle, "u");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finding/finding-1").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                name_of(window, "proofread-file-findings/src/more.rs").is_none(),
                "an open file has its cards, not a count"
            );
        })
        .expect("open again");
    }

    #[gpui_kit::test]
    fn tab_goes_from_the_diff_into_a_card_and_out_again_without_being_trapped(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "A card to tab through");
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-finding-edit/finding-1");
            assert_eq!(
                window
                    .find("proofread-finding-edit/finding-1")
                    .label()
                    .map(str::to_owned),
                Some("Edit this finding".to_owned())
            );
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(
                focused_id(window).as_deref(),
                Some("proofread-finding-more/finding-1"),
                "the menu is next"
            );
            assert_eq!(
                window
                    .find("proofread-finding-more/finding-1")
                    .label()
                    .map(str::to_owned),
                Some("More about this finding".to_owned())
            );
            let mut seen = Vec::new();
            for _ in 0..4 {
                window.press("tab", cx);
                window.render_frame(cx);
                seen.push(focused_id(window));
            }
            assert!(
                seen.iter().all(
                    |id| id.as_deref() != Some("proofread-finding-edit/finding-1")
                        && id.as_deref() != Some("proofread-finding-more/finding-1")
                ),
                "Tab left the card: {seen:?}"
            );
            assert!(
                seen.windows(2).any(|pair| pair[0] != pair[1]),
                "focus keeps moving: {seen:?}"
            );
            for _ in 0..8 {
                if focused_id(window).as_deref() == Some("proofread-finding-more/finding-1") {
                    break;
                }
                window.press("shift-tab", cx);
                window.render_frame(cx);
            }
            assert_eq!(
                focused_id(window).as_deref(),
                Some("proofread-finding-more/finding-1"),
                "Shift+Tab comes back into the card"
            );
        })
        .expect("tab through the card");
    }
}

mod findings_tab {
    use super::composer::{MORE, long_file, reading, reading_with};
    use super::*;

    fn tall(cx: &mut TestAppContext, data: &Data) -> AnyWindowHandle {
        let (handle, _fixture) = reading(cx, data);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        settle_until(cx, handle, |_, _| true);
        handle
    }

    fn write_on(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
        press(cx, handle, key);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, words);
        press(cx, handle, "secondary-enter");
    }

    fn rows(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<(String, String)> {
        cx.update_window(handle, |_, window, _| support::finding_rows(window))
            .expect("the rows")
    }

    fn order(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<String> {
        rows(cx, handle).into_iter().map(|(id, _)| id).collect()
    }

    fn row_of(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> String {
        rows(cx, handle)
            .into_iter()
            .find(|(row, _)| row == id)
            .map(|(_, label)| label)
            .unwrap_or_else(|| panic!("a row for {id}"))
    }

    fn click_row(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
        click(cx, handle, &format!("proofread-finding-row/{id}"));
    }

    fn card_is_on_screen(window: &Window, id: &str) -> bool {
        let viewport = window.viewport_size();
        window
            .try_find(format!("proofread-finding/{id}"))
            .is_some_and(|card| {
                let bounds = card.bounds();
                card.visible()
                    && bounds.top() >= gpui_kit::px(0.)
                    && bounds.bottom() <= viewport.height
            })
    }

    fn notice(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
        cx.update_window(handle, |_, window, _| {
            label_of(window, "proofread-finding-notice")
        })
        .expect("the notice")
    }

    #[gpui_kit::test]
    fn the_tab_lists_every_finding_whole_change_first_then_in_file_order_each_with_its_place_words_and_stand(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "line words");
        support::show_files(cx, handle);
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "enter");
        write_on(cx, handle, "shift-c", "more words");
        support::write_finding_on(cx, handle, 2);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "whole words");
        press(cx, handle, "secondary-enter");
        support::show_files(cx, handle);
        open_file(
            cx,
            handle,
            "Modified, binary file, no text diff: assets/logo.bin",
        );
        press(cx, handle, "enter");
        write_on(cx, handle, "shift-c", "logo words");

        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-list-tabs").as_deref(),
                None,
                "the strip itself has no name"
            );
            assert!(
                sees(window, "Findings · 4"),
                "the tab's count is the number of findings: {:#?}",
                visible_labels(window)
            );
        })
        .expect("the count");
        // The whole change first, then the files in the order they are read: the
        // logo, the library, the new file.
        assert_eq!(
            order(cx, handle),
            ["finding-3", "finding-4", "finding-1", "finding-2"]
        );
        let whole = row_of(cx, handle, "finding-3");
        assert!(
            whole.contains("the whole comparison: whole words") && whole.contains("Not sent"),
            "{whole}"
        );
        let logo = row_of(cx, handle, "finding-4");
        assert!(
            logo.contains("file assets/logo.bin: logo words"),
            "the file's own place: {logo}"
        );
        let line = row_of(cx, handle, "finding-1");
        assert!(
            line.contains("line 3 of src/lib.rs (modified side): line words"),
            "{line}"
        );
    }

    #[gpui_kit::test]
    fn an_empty_draft_says_so_and_how_to_write_a_finding(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let empty = label_of(window, "proofread-findings-empty").expect("an empty note");
            assert!(empty.starts_with("No findings yet."), "{empty}");
            assert!(empty.contains("c") && empty.contains("Shift+C"), "{empty}");
            assert!(sees(window, "Findings · 0"));
            assert!(
                window.try_find("proofread-write-finding").is_some(),
                "the Finding button is in the row above"
            );
        })
        .expect("the empty tab");
    }

    #[gpui_kit::test]
    fn the_finding_button_writes_on_the_line_the_file_or_the_whole_change(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        show_findings(cx, handle);
        for (index, place) in [(0usize, "Line 3"), (1, "The file"), (2, "The whole change")] {
            support::write_finding_on(cx, handle, index);
            settle_until(cx, handle, |window, _| finding_input(window).is_some());
            cx.update_window(handle, |_, window, _| {
                let id = ["line", "file", "change"][index];
                assert_eq!(
                    window
                        .try_find(format!("proofread-composer-scope-{id}"))
                        .and_then(|segment| segment.checked()),
                    Some(true),
                    "the composer opens on {place}: {:#?}",
                    visible_labels(window)
                );
            })
            .expect("the composer");
            click(cx, handle, "proofread-composer-discard");
        }
    }

    #[gpui_kit::test]
    fn choosing_a_finding_scrolls_the_diff_to_its_card_and_the_tab_marks_it(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading_with(cx, &data, ("src/long.rs", long_file().as_bytes()));
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        open_file(cx, handle, "Added: src/long.rs");
        press(cx, handle, "enter");
        for _ in 0..90 {
            press(cx, handle, "down");
        }
        write_on(cx, handle, "c", "Deep in the file");
        support::show_files(cx, handle);
        open_file(cx, handle, "Modified: src/lib.rs");
        settle_until(cx, handle, |window, _| {
            !card_is_on_screen(window, "finding-1")
        });

        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let row = window.find("proofread-finding-row/finding-1");
            assert_ne!(row.selected(), Some(true), "nothing is chosen yet");
        })
        .expect("before");
        click_row(cx, handle, "finding-1");
        settle_until(cx, handle, |window, _| {
            card_is_on_screen(window, "finding-1")
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-finding-row/finding-1").selected(),
                Some(true),
                "the tab marks the chosen finding"
            );
        })
        .expect("after");
    }

    #[gpui_kit::test]
    fn in_single_file_choosing_a_finding_in_another_file_changes_the_file(cx: &mut TestAppContext) {
        let data = Data::new();
        let (handle, _fixture) = reading_with(cx, &data, ("src/more.rs", MORE.as_bytes()));
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "enter");
        write_on(cx, handle, "shift-c", "About the new file");
        support::show_files(cx, handle);
        open_file(cx, handle, "Modified: src/lib.rs");
        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx)
        })
        .expect("one file at a time");
        settle_until(cx, handle, |window, _| {
            support::read_path(window).as_deref() == Some("src/lib.rs")
        });
        show_findings(cx, handle);
        click_row(cx, handle, "finding-1");
        settle_until(cx, handle, |window, _| {
            support::read_path(window).as_deref() == Some("src/more.rs")
                && window.try_find("proofread-finding/finding-1").is_some()
        });
    }

    #[gpui_kit::test]
    fn choosing_a_finding_in_a_reviewed_file_opens_the_file_and_keeps_the_mark(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, _fixture) = reading_with(cx, &data, ("src/more.rs", MORE.as_bytes()));
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "enter");
        write_on(cx, handle, "shift-c", "About the file");
        press(cx, handle, "down");
        write_on(cx, handle, "c", "About a line");
        press(cx, handle, "r");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finding/finding-1").is_none()
                && window.try_find("proofread-finding/finding-2").is_none()
        });
        show_findings(cx, handle);
        for id in ["finding-1", "finding-2"] {
            if window_has(cx, handle, "proofread-finding/finding-1") {
                press(cx, handle, "u");
                press(cx, handle, "r");
            }
            click_row(cx, handle, id);
            settle_until(cx, handle, |window, _| {
                window.try_find(format!("proofread-finding/{id}")).is_some()
            });
        }
        support::show_files(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                visible_labels(window)
                    .iter()
                    .any(|label| label.starts_with("Added: src/more.rs")
                        && label.contains("reviewed")),
                "the mark stays: {:#?}",
                visible_labels(window)
            );
        })
        .expect("the mark");
    }

    fn window_has(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
        cx.update_window(handle, |_, window, _| {
            window.try_find(id.to_owned()).is_some()
        })
        .expect("look")
    }

    #[gpui_kit::test]
    fn choosing_a_whole_change_finding_brings_its_card_into_view_in_the_pinned_strip(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        for n in 1..=8 {
            let words = format!(
                "Finding number {n}. {}",
                "It says enough that the card wraps over several lines of the strip. ".repeat(4)
            );
            support::write_finding_on(cx, handle, 2);
            settle_until(cx, handle, |window, _| finding_input(window).is_some());
            write(cx, handle, &words);
            press(cx, handle, "secondary-enter");
        }
        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let strip = window.find("proofread-whole-change").bounds();
            let card = window.find("proofread-finding/finding-1").bounds();
            assert!(
                card.bottom() > strip.bottom() || card.top() < strip.top(),
                "the first card is out of the strip's view: {card:?} in {strip:?}"
            );
        })
        .expect("before");
        click_row(cx, handle, "finding-1");
        settle_until(cx, handle, |window, _| {
            let strip = window.find("proofread-whole-change").bounds();
            let card = window.find("proofread-finding/finding-1").bounds();
            card.top() >= strip.top() - gpui_kit::px(1.)
                && card.bottom() <= strip.bottom() + gpui_kit::px(1.)
        });
    }

    #[gpui_kit::test]
    fn f_goes_to_the_next_finding_from_the_diff_and_from_the_tab_and_wraps_with_a_note(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "first in the library");
        press(cx, handle, "down");
        write_on(cx, handle, "c", "second in the library");
        support::write_finding_on(cx, handle, 2);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "whole words");
        press(cx, handle, "secondary-enter");
        show_findings(cx, handle);
        // The reading order: the whole change, then the library's two lines.
        assert_eq!(order(cx, handle), ["finding-3", "finding-1", "finding-2"]);
        let chosen = |cx: &mut TestAppContext| -> Vec<String> {
            cx.update_window(handle, |_, window, _| {
                support::finding_rows(window)
                    .into_iter()
                    .filter(|(id, _)| {
                        window
                            .find(format!("proofread-finding-row/{id}"))
                            .selected()
                            == Some(true)
                    })
                    .map(|(id, _)| id)
                    .collect()
            })
            .expect("the chosen row")
        };
        click_label(cx, handle, "Select Modified line 3");
        press(cx, handle, "f");
        assert_eq!(chosen(cx), ["finding-3"], "the first one, with none chosen");
        press(cx, handle, "f");
        assert_eq!(chosen(cx), ["finding-1"]);
        click_row(cx, handle, "finding-1");
        press(cx, handle, "f");
        assert_eq!(chosen(cx), ["finding-2"]);
        assert_eq!(notice(cx, handle), None, "no note before the last");
        press(cx, handle, "f");
        assert_eq!(chosen(cx), ["finding-3"], "after the last it wraps");
        let note = notice(cx, handle).expect("a note in the diff bar");
        assert!(note.contains("last finding"), "{note}");
    }

    #[gpui_kit::test]
    fn f_is_a_letter_in_a_composer_and_does_nothing_without_findings(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "one finding");
        press(cx, handle, "down");
        press(cx, handle, "c");
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "f");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some("f".to_owned()),
                "typed in the composer, f is a letter"
            );
        })
        .expect("the letter");
        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_ne!(
                window.find("proofread-finding-row/finding-1").selected(),
                Some(true),
                "and it chose nothing"
            );
        })
        .expect("nothing chosen");
    }

    #[gpui_kit::test]
    fn a_finding_being_written_and_kept_text_are_listed_as_such(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        press(cx, handle, "c");
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "Half a thought");
        show_findings(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let writing = support::writing_rows(window);
            assert_eq!(writing.len(), 1, "{writing:#?}");
            assert!(writing[0].contains("Writing now"), "{}", writing[0]);
            assert!(writing[0].contains("src/lib.rs"), "{}", writing[0]);
            assert!(sees(window, "Findings · 0"), "it is not a finding yet");
        })
        .expect("writing now");
        cx.update_window(handle, |_, window, cx| {
            let input = finding_input(window).expect("the composer's text");
            click_element(window, &input, cx);
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("close the composer");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(finding_input(window).is_none());
            let writing = support::writing_rows(window);
            assert_eq!(writing.len(), 1, "kept text is listed: {writing:#?}");
            assert!(
                writing[0].contains("Unfinished draft · Resume"),
                "{}",
                writing[0]
            );
            assert!(writing[0].contains("Half a thought"));
            assert!(window.try_find("proofread-findings-empty").is_none());
            let id = window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .find_map(|row| {
                    row.path()
                        .last()
                        .map(ToString::to_string)
                        .filter(|id| id.starts_with("proofread-finding-writing/"))
                })
                .expect("the row");
            window.click(id, cx);
        })
        .expect("continue");
        settle_until(cx, handle, |window, _| {
            finding_input(window).is_some_and(|input| input.value() == Some("Half a thought"))
        });
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finding-row/finding-1").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                support::writing_rows(window).is_empty(),
                "saved, it is a finding and no longer being written"
            );
            assert!(sees(window, "Findings · 1"));
        })
        .expect("saved");
    }

    #[gpui_kit::test]
    fn choosing_a_paused_draft_keeps_the_other_composers_words(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "shift-c");
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "A file question");
        press(cx, handle, "escape");
        support::write_finding_on(cx, handle, 2);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "A review question");
        show_findings(cx, handle);
        for (row, words) in [
            ("file:src/lib.rs", "A file question"),
            ("change", "A review question"),
        ] {
            click(cx, handle, &format!("proofread-finding-writing/{row}"));
            settle_until(cx, handle, |window, _| {
                finding_input(window).is_some_and(|input| input.value() == Some(words))
            });
        }
    }

    #[gpui_kit::test]
    fn choosing_a_paused_draft_does_not_replace_words_that_could_not_be_kept(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "shift-c");
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "A file question");
        press(cx, handle, "escape");
        open_file(cx, handle, "Modified: src/lib.rs");
        let place = cx
            .update_window(handle, |_, window, _| {
                label_of(window, "proofread-file-indicator")
            })
            .expect("the reading place")
            .expect("a file on screen");
        support::write_finding_on(cx, handle, 2);
        settle_until(cx, handle, |window, _| finding_input(window).is_some());
        write(cx, handle, "A review question");
        show_findings(cx, handle);

        // The device refuses the write, as a full or vanished disk does.
        let main = data.drafts().pop().expect("the saved draft");
        let backup = data.dir.path().join("previous-draft");
        std::fs::rename(&main, &backup).unwrap();
        std::fs::create_dir(&main).unwrap();

        click(cx, handle, "proofread-finding-writing/file:src/more.rs");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                finding_input(window).and_then(|input| input.value().map(str::to_owned)),
                Some("A review question".to_owned()),
                "the words that could not be kept are still the ones in the editor"
            );
            assert_eq!(
                label_of(window, "proofread-file-indicator"),
                Some(place.clone()),
                "and the review did not move to the other draft's file"
            );
            assert!(
                label_of(window, "proofread-composer-problem")
                    .is_some_and(|words| words.contains("Could not finish saving")),
                "the editor says why: {:?}",
                label_of(window, "proofread-composer-problem")
            );
        })
        .expect("the unchanged editor");

        std::fs::remove_dir(&main).unwrap();
        std::fs::rename(&backup, &main).unwrap();
        click(cx, handle, "proofread-finding-writing/file:src/more.rs");
        settle_until(cx, handle, |window, _| {
            finding_input(window)
                .and_then(|input| input.value().map(str::to_owned))
                .is_some_and(|words| words == "A file question")
                && label_of(window, "proofread-file-indicator").as_deref() != Some(place.as_str())
        });
    }

    #[gpui_kit::test]
    fn an_unmatched_finding_whose_file_left_the_review_is_listed_with_its_three_ways_out(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let (handle, fixture) = reading_with(cx, &data, ("src/more.rs", MORE.as_bytes()));
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
        );
        open_file(cx, handle, "Added: src/more.rs");
        press(cx, handle, "enter");
        press(cx, handle, "down");
        write_on(cx, handle, "c", "Why a beta?");
        press(cx, handle, "down");
        write_on(cx, handle, "c", "And why a gamma?");
        let old_tip = fixture.topic_tip.clone();
        let _ = old_tip;
        // The new file leaves the review: the push puts the tree back to what
        // the target has for it, which is nothing.
        push_to_topic(
            &fixture,
            &[
                ("src/lib.rs", LIB_AFTER.as_bytes()),
                ("moved.txt", b"same words\n"),
                ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
            ],
            "Drop the new file",
        );
        tick(cx, handle);
        settle_until(cx, handle, |window, _| notice_of(window).is_some());
        press_key(cx, handle, "secondary-shift-u");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-update-summary").is_some()
                && window.try_find("proofread-revision-notice").is_none()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-finding/finding-1").is_none(),
                "its file has no header to hang a card under"
            );
        })
        .expect("not in the diff");

        show_findings(cx, handle);
        assert_eq!(order(cx, handle), ["finding-1", "finding-2"]);
        let label = row_of(cx, handle, "finding-1");
        assert!(
            label.contains("line 1 of src/more.rs (modified side), not found in this review"),
            "what it was written on, in place: {label}"
        );
        assert!(label.contains("Written against "), "the revisions: {label}");
        assert!(
            label.contains("It said: fn alpha() {}"),
            "the text: {label}"
        );
        assert!(label.contains("Why a beta?"));
        cx.update_window(handle, |_, window, _| {
            for id in ["finding-1", "finding-2"] {
                for way in ["keep", "place", "remove"] {
                    assert!(
                        window
                            .try_find(format!("proofread-findings-{way}/{id}"))
                            .is_some(),
                        "{way} is offered on {id}"
                    );
                }
            }
        })
        .expect("the ways out");

        support::show_files(cx, handle);
        open_file(cx, handle, "Modified: src/lib.rs");
        click_label(cx, handle, "Select Modified line 4");
        show_findings(cx, handle);
        click(cx, handle, "proofread-findings-place/finding-1");
        settle_until(cx, handle, |window, _| {
            window
                .try_find("proofread-findings-keep/finding-1")
                .is_none()
        });
        let placed = row_of(cx, handle, "finding-1");
        assert!(
            placed.contains("line 4 of src/lib.rs (modified side)")
                && !placed.contains("not found in this review"),
            "{placed}"
        );
        click(cx, handle, "proofread-findings-keep/finding-2");
        settle_until(cx, handle, |window, _| {
            window
                .try_find("proofread-findings-keep/finding-2")
                .is_none()
        });
        assert!(row_of(cx, handle, "finding-2").contains("You kept it as it is."));
        click(cx, handle, "proofread-findings-remove/finding-2");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finding-row/finding-2").is_none()
        });
        assert_eq!(order(cx, handle), ["finding-1"]);
    }

    #[gpui_kit::test]
    fn the_draft_panel_and_its_key_are_gone(cx: &mut TestAppContext) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "A finding");
        press(cx, handle, "secondary-alt-d");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-draft-panel").is_none());
            assert!(window.try_find("proofread-draft-toggle").is_none());
        })
        .expect("no panel");
    }

    #[gpui_kit::test]
    fn what_the_draft_panel_offered_is_reachable_from_the_header_and_the_palette(
        cx: &mut TestAppContext,
    ) {
        let data = Data::new();
        let handle = tall(cx, &data);
        press(cx, handle, "down");
        write_on(cx, handle, "c", "A finding");
        for (query, id) in [
            ("agent handoff", "handoff"),
            ("run an analyzer", "run-analyzer"),
            ("plugin runs", "plugin-runs"),
            ("next finding", "next-finding"),
            ("finding on the whole", "write-comparison-finding"),
        ] {
            let label = cx
                .update_window(handle, |_, window, cx| {
                    support::command_label(window, cx, query, id)
                })
                .expect("the palette");
            assert!(label.is_some(), "the palette lists {id}");
        }
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-finish-open").is_some()
                    || window.try_find("proofread-review-finish").is_some()
                    || sees_part(window, "Finish review"),
                "Finish review stays in the header"
            );
        })
        .expect("the header");
    }
}

mod markdown_words {
    use super::*;

    const CARD: &str = "proofread-finding/finding-1";

    fn save_on_line_three(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        fixture: &Fixture,
        words: &str,
    ) {
        review_topic(cx, handle, fixture);
        open_file(cx, handle, "Modified: src/lib.rs");
        click_label(cx, handle, "Select Modified line 3");
        support::write_finding_on(cx, handle, 0);
        type_and_save(cx, handle, words, false);
        settle_until(cx, handle, |window, _| window.try_find(CARD).is_some());
    }

    #[gpui_kit::test]
    fn a_finding_is_shown_as_markdown_on_its_card(cx: &mut TestAppContext) {
        let fixture = fixture();
        let data = Data::new();
        let handle = data.open(cx);
        save_on_line_three(cx, handle, &fixture, support::markdown::WORDS);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let painted = support::markdown::painted_under(window, CARD);
            assert!(
                painted
                    .iter()
                    .any(|text| text == support::markdown::WORDS_SHOWN),
                "the words are drawn without their marks: {painted:?}"
            );
            assert!(
                painted.iter().all(|text| !text.contains("**")),
                "{painted:?}"
            );
            assert_eq!(
                support::markdown::underlines_in(window, CARD),
                1,
                "the link is underlined"
            );
            assert_eq!(
                window.find("proofread-finding-words/finding-1").label(),
                Some(support::markdown::WORDS),
                "a screen reader is given the words as they were written"
            );
            support::markdown::click_first_link(window, CARD, cx);
        })
        .expect("the card");
        cx.run_until_parked();
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://example.com"),
            "a web link opens when it is clicked"
        );
    }

    #[gpui_kit::test]
    fn drawing_a_finding_fetches_no_image_and_opens_no_link(cx: &mut TestAppContext) {
        let fixture = fixture();
        let data = Data::new();
        let listener = support::markdown::watch_for_fetches(cx);
        let handle = data.open(cx);
        let words = support::markdown::words_with_image(&listener);
        save_on_line_three(cx, handle, &fixture, &words);
        settle_until(cx, handle, |window, _| {
            !support::markdown::painted_under(window, CARD).is_empty()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                support::markdown::shows_raw_html_as_text(&support::markdown::painted_under(
                    window, CARD
                )),
                "raw HTML is shown as text, not drawn"
            );
        })
        .unwrap();
        assert!(
            !support::markdown::was_dialed(&listener),
            "the image address was never asked for"
        );
        assert_eq!(cx.opened_url(), None, "no link was opened by drawing it");
    }

    #[gpui_kit::test]
    fn a_link_to_a_local_file_is_not_a_link(cx: &mut TestAppContext) {
        let fixture = fixture();
        let data = Data::new();
        let handle = data.open(cx);
        save_on_line_three(cx, handle, &fixture, "[a local file](file:///etc/passwd)");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                support::markdown::underlines_in(window, CARD),
                0,
                "only a web address is drawn as a link"
            );
            assert!(
                support::markdown::painted_under(window, CARD)
                    .iter()
                    .any(|text| text.contains("a local file")),
                "the words are still shown"
            );
        })
        .expect("the card");
    }
}
