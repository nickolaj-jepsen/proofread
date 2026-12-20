pub mod markdown;
pub mod painted;
pub mod plugins;

use std::future::Future as _;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, MouseButton, Role, TestAppContext, Window,
};
use proofread::{ExtensionSources, Proofread, StateStore};

#[allow(dead_code)]
pub enum Entry {
    Default,
    Sources(ExtensionSources),
    State(ExtensionSources, Option<StateStore>),
    NoStateDirectory(ExtensionSources),
    Repository(ExtensionSources, Option<StateStore>, std::path::PathBuf),
}

pub fn open_app(cx: &mut TestAppContext, entry: Entry) -> (AnyWindowHandle, Entity<Proofread>) {
    let opening = cx.update(|cx| match entry {
        Entry::Default => proofread::open(cx),
        Entry::Sources(sources) => proofread::open_with(sources, cx),
        Entry::State(sources, state) => proofread::open_with_state(sources, state, cx),
        Entry::NoStateDirectory(sources) => proofread::open_without_state_directory(sources, cx),
        Entry::Repository(sources, state, repository) => {
            proofread::open_with_repository(sources, state, repository, cx)
        }
    });
    settle_opening(cx, opening)
}

/// Writes the preferences of a window whose state is in `<root>/state`.
pub fn prefer(root: &std::path::Path, mode: &str) {
    declare(root, "preferences.json", mode);
}

pub fn declare(root: &std::path::Path, document: &str, mode: &str) {
    write_settings(
        &root.join("state/config").join(document),
        &format!(r#""coverage": "{mode}""#),
    );
}

/// The preferences of a window whose workspace is saved in `state`.
pub fn preferences_beside(state: &std::path::Path) -> std::path::PathBuf {
    state.with_file_name("config").join("preferences.json")
}

pub fn write_preferences(state: &std::path::Path, values: &str) {
    write_settings(&preferences_beside(state), values);
}

/// Writes a document that holds `values`, the inside of a JSON object.
pub fn write_settings(file: &std::path::Path, values: &str) {
    std::fs::create_dir_all(file.parent().expect("a directory")).expect("the config directory");
    std::fs::write(file, format!("{{\"version\": 1, {values}}}")).expect("write the document");
}

/// The reviewer goes to another program and comes back.
pub fn refocus(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let mut visual = gpui_kit::VisualTestContext::from_window(handle, cx);
    visual.deactivate_window();
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
}

pub fn settle_opening(
    cx: &mut TestAppContext,
    opening: proofread::Opening,
) -> (AnyWindowHandle, Entity<Proofread>) {
    cx.run_until_parked();
    let mut opening = std::pin::pin!(opening);
    match opening
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(opened) => opened.expect("open the production Proofread window"),
        std::task::Poll::Pending => panic!("the production Proofread window did not open"),
    }
}

/// The Kit names a diff's source line by its value, so a line's text is its
/// name as a control's label is.
pub fn name(element: &ElementSnapshot) -> Option<&str> {
    element.label().or_else(|| {
        (element.role() == Some(Role::Label))
            .then(|| element.value())
            .flatten()
    })
}

pub fn in_pinned_header(path: &[gpui_kit::ElementId]) -> bool {
    path.iter().any(|id| {
        matches!(id, gpui_kit::ElementId::NamedInteger(name, _) if name == "diff-pinned-header")
    })
}

pub fn find_all_by_name(window: &Window, name: &str) -> Vec<ElementSnapshot> {
    window
        .elements()
        .into_iter()
        .filter(|element| self::name(element) == Some(name))
        .collect()
}

/// The control, not Ctrl+K: a test that has just closed a dialog or removed the
/// control that held the keyboard has nothing focused yet, where a reviewer's
/// keypress comes a moment later.
#[allow(dead_code)]
pub fn run_command(window: &mut Window, cx: &mut App, name: &str) {
    window.click("proofread-commands", cx);
    window.render_frame(cx);
    window.input(name, cx);
    window.render_frame(cx);
    window.press("enter", cx);
}

#[allow(dead_code)]
pub fn start_comparison(window: &mut Window, cx: &mut App) {
    window.click("proofread-review-switch", cx);
    window.render_frame(cx);
    window.click("proofread-review-start/branches", cx);
}

#[allow(dead_code)]
pub fn can_compare(window: &Window) -> bool {
    window.try_find("proofread-titlebar-repository").is_some()
        || window.try_find("proofread-branch-title").is_some()
}

#[allow(dead_code)]
pub fn command_label(window: &mut Window, cx: &mut App, query: &str, id: &str) -> Option<String> {
    window.click("proofread-commands", cx);
    window.render_frame(cx);
    window.input(query, cx);
    window.render_frame(cx);
    let label = window
        .try_find(format!("proofread-command/{id}"))
        .and_then(|row| row.label().map(str::to_owned));
    // Esc clears a typed query before it closes the palette.
    for _ in 0..2 {
        if window.try_find("proofread-picker").is_some() {
            window.press("escape", cx);
            window.render_frame(cx);
        }
    }
    label
}

#[allow(dead_code)]
pub fn run_command_via(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    cx.update_window(handle, |_, window, cx| run_command(window, cx, name))
        .expect("run a command from the palette");
}

#[allow(dead_code)]
pub fn highlighted_menu_row(window: &Window) -> Option<String> {
    let elements = window.elements();
    let selected: Vec<_> = elements
        .iter()
        .filter(|element| element.selected() == Some(true))
        .collect();
    elements.iter().find_map(|element| {
        let Some(gpui_kit::ElementId::Name(id)) = element.path().last() else {
            return None;
        };
        (id.starts_with("proofread-review-preset/")
            && selected
                .iter()
                .any(|chosen| element.path().starts_with(chosen.path())))
        .then(|| id.to_string())
    })
}

pub fn assert_highlighted(window: &Window, destination: &str) {
    let item = window.find(destination.to_owned());
    let options = gpui_kit::test::TestQueryExt::find_all_by_role(window, Role::ListBoxOption);
    let option = options
        .iter()
        .find(|option| item.path().starts_with(option.path()))
        .expect("the destination belongs to a standard Command row");
    assert_eq!(
        option.selected(),
        Some(true),
        "the destination is visibly highlighted"
    );
}

pub fn review_rows(window: &Window) -> Vec<(String, String)> {
    let mut rows: Vec<_> = window
        .find_all_by_role(Role::Button)
        .into_iter()
        .filter(|row| row.visible())
        .filter_map(|row| {
            let id = row.path().last().map(ToString::to_string)?;
            let label = row.label()?.to_owned();
            Some((row.bounds().origin.y, id, label))
        })
        .filter(|(_, id, _)| id.starts_with("proofread-review-choice/"))
        .collect();
    rows.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("a row's position"));
    rows.into_iter().map(|(_, id, label)| (id, label)).collect()
}

pub fn review_row(window: &Window, words: &str) -> Option<String> {
    let mut named = review_rows(window)
        .into_iter()
        .filter(|(_, label)| label.starts_with(words));
    let row = named.next().map(|(id, _)| id);
    assert!(
        named.next().is_none(),
        "{words:?} names more than one row of the review picker"
    );
    row
}

pub fn click_review_row(window: &mut Window, cx: &mut App, words: &str) {
    let row =
        review_row(window, words).unwrap_or_else(|| panic!("the review picker lists {words:?}"));
    window.click(row, cx);
}

pub fn picker_input(window: &mut Window) -> Option<ElementSnapshot> {
    window.try_find("proofread-picker")?;
    let mut inputs = window
        .within("proofread-picker")
        .find_all_by_role(Role::TextInput);
    assert!(inputs.len() <= 1, "one standard Command query input");
    inputs.pop()
}

pub fn click_picker_input(window: &mut Window, cx: &mut App) {
    let center = picker_input(window)
        .expect("the picker query input")
        .bounds()
        .center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

#[allow(dead_code)]
pub fn worktree_is_current(window: &Window, name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-worktree/{name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

#[allow(dead_code)]
pub fn is_inspecting(window: &Window, full_name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-ref/{full_name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

#[allow(dead_code)]
pub fn no_ref_marked(window: &Window) -> bool {
    let in_sidebar = |row: &ElementSnapshot, prefix: &str| {
        row.path()
            .iter()
            .any(|id| id.to_string().starts_with(prefix))
    };
    let rows = window.find_all_by_role(Role::TreeItem);
    let worktree = "proofread-sidebar-worktree/";
    rows.iter().any(|row| in_sidebar(row, worktree))
        && !rows
            .iter()
            .any(|row| row.selected() == Some(true) && !in_sidebar(row, worktree))
}

/// Choose a tab of the Finish review panel: 0 is the forge's review, 1 the
/// agent handoff.
#[allow(dead_code)]
pub fn choose_finish_destination(cx: &mut TestAppContext, handle: AnyWindowHandle, index: usize) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window
            .within("proofread-finish-destinations")
            .click(index, cx);
        window.render_frame(cx);
    })
    .expect("choose a tab of the Finish review panel");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Press Finding and choose its place as a reviewer does: 0 writes
/// on the selected line, 1 on the file, 2 on the whole change (which has no key).
#[allow(dead_code)]
pub fn write_finding_on(cx: &mut TestAppContext, handle: AnyWindowHandle, place: usize) {
    let scope = format!(
        "proofread-composer-scope-{}",
        ["line", "file", "change"][place]
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-write-finding", cx);
    })
    .expect("press Finding");
    until_on_screen(cx, handle, &scope);
    cx.update_window(handle, |_, window, cx| {
        if window.find(scope.clone()).checked() != Some(true) {
            window.click(scope.clone(), cx);
        }
    })
    .expect("choose the finding's place");
    until_on_screen(cx, handle, &scope);
}

/// The diff scrolls the editor into view over a few frames.
fn until_on_screen(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    for _ in 0..20 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        let shown = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id.to_owned()).is_some_and(|found| {
                    let bounds = found.bounds();
                    found.visible() && bounds.bottom() <= window.viewport_size().height
                })
            })
            .expect("render");
        if shown {
            return;
        }
    }
    panic!("{id} did not come on screen");
}

#[allow(dead_code)]
pub fn show_sidebar(window: &mut Window, cx: &mut App) {
    let shown = window
        .try_find("proofread-sidebar")
        .is_some_and(|sidebar| sidebar.visible() && sidebar.bounds().size.width > gpui_kit::px(1.));
    if !shown {
        window.press("secondary-b", cx);
        window.render_frame(cx);
    }
}

#[allow(dead_code)]
fn choice_words(choice_id: &str) -> &'static str {
    match choice_id {
        "proofread-files-view-continuous" => "Continuous",
        "proofread-files-view-single" => "Single file",
        "proofread-diff-layout-unified" => "Unified",
        "proofread-diff-layout-split" => "Split",
        "proofread-branch-mode/merge-base" => "Merge base",
        "proofread-branch-mode/tip-to-tip" => "Tip to tip",
        other => panic!("not a choice of the View menu: {other}"),
    }
}

/// The menu closes when the update that chose is over: park before the next key
/// or click.
#[allow(dead_code)]
pub fn choose_reading(window: &mut Window, cx: &mut App, choice_id: &str) {
    let words = choice_words(choice_id);
    let find = |window: &Window| {
        window
            .find_all_by_label(words)
            .into_iter()
            .chain(window.find_all_by_label("Split, when the window is wider"))
            .find(|entry| {
                entry.visible()
                    && entry.role() == Some(Role::MenuItem)
                    && entry.label().is_some_and(|label| {
                        label == words || label.starts_with(&format!("{words},"))
                    })
            })
    };
    let entry = match find(window) {
        Some(entry) => entry,
        None => {
            window.click("proofread-diff-view-menu", cx);
            window.render_frame(cx);
            find(window).unwrap_or_else(|| panic!("the View menu has `{words}`"))
        }
    };
    let center = entry.bounds().center();
    window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
    window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    window.render_frame(cx);
    window.render_frame(cx);
}

pub fn has_file_history_button(window: &Window) -> bool {
    window.find_all_by_role(Role::Button).iter().any(|button| {
        matches!(button.path().last(), Some(gpui_kit::ElementId::Name(id)) if id.starts_with("proofread-follow-file/"))
    })
}

fn current_change(window: &Window) -> Option<(String, String)> {
    window.elements().into_iter().find_map(|element| {
        let path = match element.path().last()? {
            gpui_kit::ElementId::Name(name) => name.strip_prefix("proofread-file-path/")?,
            _ => return None,
        };
        Some((path.to_owned(), element.description()?.to_owned()))
    })
}

#[allow(dead_code)]
pub fn change_indicator(window: &Window) -> Option<String> {
    current_change(window).map(|(_, words)| words)
}

#[allow(dead_code)]
pub fn file_header_says(window: &Window, path: &str) -> String {
    [
        "proofread-file-path",
        "proofread-file-banner",
        "proofread-header-note",
        "proofread-no-text-diff",
    ]
    .into_iter()
    .filter_map(|part| {
        let said = window.find_all(format!("{part}/{path}"));
        said.first()?.label().map(str::to_owned)
    })
    .filter(|said| !said.is_empty())
    .collect::<Vec<_>>()
    .join(" | ")
}

#[allow(dead_code)]
pub fn read_path(window: &Window) -> Option<String> {
    window
        .try_find("proofread-selected-path")
        .and_then(|path| path.label().map(str::to_owned))
        .or_else(|| current_change(window).map(|(path, _)| path))
}

#[allow(dead_code)]
pub fn read_single_file(window: &mut Window, cx: &mut App) {
    choose_reading(window, cx, "proofread-files-view-single");
}

#[allow(dead_code)]
pub fn read_continuously(window: &mut Window, cx: &mut App) {
    choose_reading(window, cx, "proofread-files-view-continuous");
}

#[allow(dead_code)]
pub fn is_chosen(window: &Window, choice_id: &str) -> bool {
    let words = choice_words(choice_id);
    window
        .try_find("proofread-diff-view-menu")
        .and_then(|menu| menu.label().map(str::to_owned))
        .is_some_and(|label| label.split(" · ").skip(1).any(|part| part == words))
}

#[allow(dead_code)]
pub fn focus_finish_summary(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    let center = window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Summary of the review"))
        .expect("the summary field of the Finish review panel")
        .bounds()
        .center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// 0 is Files, 1 Findings, 2 Threads.
#[allow(dead_code)]
pub fn open_list_tab(window: &mut Window, cx: &mut App, index: usize) {
    window.render_frame(cx);
    window.within("proofread-list-tabs").click(index, cx);
    window.render_frame(cx);
}

#[allow(dead_code)]
pub fn show_findings(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 1);
}

#[allow(dead_code)]
pub fn show_threads(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 2);
}

/// What the tab says, such as `Findings · 1`.
#[allow(dead_code)]
pub fn list_tab(window: &mut Window, index: usize) -> String {
    let tab = window.within("proofread-list-tabs").find(index);
    tab.label().unwrap_or_default().to_owned()
}

/// The Commits tab of a local branch review, which has no Threads tab before
/// it.
#[allow(dead_code)]
pub fn show_commits(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 2);
}

/// The row of a commit in the history, and in the Commits tab of a review.
#[allow(dead_code)]
pub fn commit_row_id(oid: &str) -> String {
    format!(
        "proofread-commit-row/{}",
        proofread_git::commit_comparison_id(oid)
    )
}

/// Leaves the branch review for one of its commits, by the menu of its row in
/// the Commits tab, which is open.
#[allow(dead_code)]
pub fn open_commit_in_history(cx: &mut TestAppContext, handle: AnyWindowHandle, oid: &str) {
    let row = commit_row_id(oid);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(row, cx);
    })
    .expect("open the commit's menu");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some("Open in the history"))
            .expect("the commit's menu");
        let at = item.bounds().center();
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .expect("choose the history");
}

#[allow(dead_code)]
pub fn show_files_tab(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 0);
}

#[allow(dead_code)]
pub fn open_list_tab_in(cx: &mut TestAppContext, handle: AnyWindowHandle, index: usize) {
    cx.update_window(handle, |_, window, cx| open_list_tab(window, cx, index))
        .expect("open the tab");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// With coverage Off the Files tab has no footer to wait for, so what settles
/// is the other views being gone.
#[allow(dead_code)]
pub fn show_files(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| show_files_tab(window, cx))
        .expect("open the Files tab");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let gone = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                [
                    "proofread-findings-tab",
                    "proofread-threads-tab",
                    "proofread-commits-tab",
                    "proofread-plugin-runs-tab",
                ]
                .iter()
                .all(|other| window.try_find((*other).to_owned()).is_none())
            })
            .expect("render");
        if gone {
            return;
        }
    }
    panic!("the Files tab did not replace the other views of the list column");
}

#[allow(dead_code)]
pub fn remove_from_card(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(format!("proofread-finding-more/{id}"), cx);
        window.render_frame(cx);
        window.within("popup-menu").click(0usize, cx);
    })
    .expect("remove from the card's menu");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Rows are read off the screen: a test that reads them while another tab of
/// the list column is showing sees none, and a negative or universal assertion
/// (`is_empty`, `all`) would pass on nothing.
#[allow(dead_code)]
pub fn assert_findings_tab_is_showing(window: &Window) {
    assert!(
        window.try_find("proofread-findings-tab").is_some(),
        "the Findings tab must be showing to read its rows"
    );
}

#[allow(dead_code)]
pub fn finding_rows(window: &Window) -> Vec<(String, String)> {
    assert_findings_tab_is_showing(window);
    let mut rows: Vec<_> = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|row| row.visible())
        .filter_map(|row| {
            let id = row
                .path()
                .last()
                .map(ToString::to_string)?
                .strip_prefix("proofread-finding-row/")?
                .to_owned();
            let top = row.bounds().origin.y;
            Some((top, id, row.label()?.to_owned()))
        })
        .collect();
    rows.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("a position"));
    rows.into_iter().map(|(_, id, label)| (id, label)).collect()
}

#[allow(dead_code)]
pub fn writing_rows(window: &Window) -> Vec<String> {
    assert_findings_tab_is_showing(window);
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|row| row.visible())
        .filter(|row| {
            row.path()
                .last()
                .map(ToString::to_string)
                .is_some_and(|id| id.starts_with("proofread-finding-writing/"))
        })
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

#[allow(dead_code)]
pub fn findings_tab_label(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::Tab)
        .into_iter()
        .filter_map(|tab| tab.label().map(str::to_owned))
        .find(|label| label.starts_with("Findings"))
}

#[allow(dead_code)]
pub fn focus_main_area(window: &mut Window, cx: &mut App) {
    let region = [
        "proofread-detail-caption",
        "proofread-commit-metadata",
        "proofread-main-area",
    ]
    .into_iter()
    .find(|region| window.try_find(*region).is_some())
    .expect("the main area");
    window.click_at(
        region,
        gpui_kit::point(gpui_kit::px(8.), gpui_kit::px(2.)),
        cx,
    );
}

/// The list column has the keyboard, on no row of it in particular.
#[allow(dead_code)]
pub fn focus_list_column(window: &mut Window, cx: &mut App) {
    let bounds = window.find("proofread-list-column").bounds();
    window.click_at(
        "proofread-list-column",
        gpui_kit::point(gpui_kit::px(8.), bounds.size.height - gpui_kit::px(4.)),
        cx,
    );
}

pub fn settle_within(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    within: std::time::Duration,
    mut done: impl FnMut(&Window) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + within;
    let mut wait = std::time::Duration::from_millis(1);
    let max_wait = std::time::Duration::from_millis(10);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the Proofread window");
        if reached {
            return true;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(max_wait);
    }
    false
}

pub fn wait_for_file(cx: &mut TestAppContext, file: &std::path::Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut wait = std::time::Duration::from_millis(1);
    let max_wait = std::time::Duration::from_millis(10);
    while std::time::Instant::now() < deadline && !file.exists() {
        cx.run_until_parked();
        std::thread::sleep(wait);
        wait = (wait * 2).min(max_wait);
    }
}

pub fn type_into(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let center = window.find(id).bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.input(text, cx);
        window.render_frame(cx);
    })
    .expect("type into the field");
}

pub fn open_comparison(window: &mut Window, cx: &mut gpui_kit::App) {
    if window.try_find("proofread-branch-merge-base").is_none() {
        show_commits(window, cx);
        window.render_frame(cx);
    }
}

/// The main button takes no press until it has been what it is for a moment.
#[allow(dead_code)]
pub fn settle_main_button(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("draw the main button");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
}

/// The arrow beside the main button, which holds its other choices.
#[allow(dead_code)]
pub fn open_main_choices(window: &mut Window, cx: &mut App, split: &'static str) {
    window.within(split).click("popup", cx);
    window.render_frame(cx);
}

#[allow(dead_code)]
pub fn save_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_main_choices(window, cx, "proofread-finish-handoff-more");
        window.within("popup-menu").click(0usize, cx);
        window.render_frame(cx);
    })
    .expect("save the handoff");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// From the diff, where `]` is the next file.
#[allow(dead_code)]
pub fn next_file(window: &mut Window, cx: &mut App) {
    focus_main_area(window, cx);
    window.press("]", cx);
    window.render_frame(cx);
}

/// A fixture that commits trees directly, or moves `HEAD` itself, leaves the
/// files of another commit behind, which the window rightly shows as
/// uncommitted changes.
pub fn match_files_to_head(repository: &git2::Repository) {
    let head = repository
        .head()
        .and_then(|head| head.peel(git2::ObjectType::Commit))
        .expect("the fixture's HEAD commit");
    repository
        .reset(&head, git2::ResetType::Hard, None)
        .expect("check the fixture's HEAD out");
}

/// The revision a branch review is pinned to on `side` ("Feature" or
/// "Target"), in the words that name the review's row.
pub fn pinned_side(window: &gpui_kit::Window, side: &str) -> Option<String> {
    let button = window.try_find("proofread-review-header")?;
    let words = button.label()?.strip_prefix("Comparison: ")?.to_owned();
    let (feature, target) = words.split_once(", Target ")?;
    match side {
        "Feature" => Some(feature.to_owned()),
        _ => Some(format!("{side} {target}")),
    }
}

/// At the plugin's page, through the palette.
#[allow(dead_code)]
pub fn open_plugin_page(window: &mut Window, cx: &mut App, id: &str) {
    let name = command_label(window, cx, "plugin…", &format!("plugin/{id}"))
        .unwrap_or_else(|| panic!("the palette lists {id}"));
    run_command(window, cx, &name);
    window.render_frame(cx);
    window.render_frame(cx);
}

/// Esc clears a search before it closes the settings.
#[allow(dead_code)]
pub fn close_settings(window: &mut Window, cx: &mut App) {
    for _ in 0..2 {
        if window.try_find("proofread-settings-pages").is_some() {
            window.press("escape", cx);
            window.render_frame(cx);
        }
    }
    assert!(window.try_find("proofread-settings-pages").is_none());
}

#[allow(dead_code)]
pub fn plugin_is_on(window: &Window, id: &str) -> bool {
    window
        .try_find(format!("proofread-plugin-switch-page/{id}"))
        .is_some_and(|switch| switch.checked() == Some(true))
}

/// What the plugin's page says in one of its parts.
#[allow(dead_code)]
pub fn plugin_page_says(window: &Window, part: &str, id: &str) -> Option<String> {
    let part = window.try_find(format!("proofread-plugin-{part}/{id}"))?;
    part.label().map(str::to_owned)
}

/// Approves the plugin on its page, or turns it on or loads it again when it is
/// approved already, and leaves the page open.
#[allow(dead_code)]
pub fn load_plugin(window: &mut Window, cx: &mut App, id: &str) {
    open_plugin_page(window, cx, id);
    let button = ["approve", "retry", "load"]
        .map(|button| format!("proofread-plugin-{button}/{id}"))
        .into_iter()
        .find(|button| window.try_find(button.clone()).is_some());
    if let Some(button) = button {
        window.click(button, cx);
    } else {
        assert!(!plugin_is_on(window, id), "{id} is on already");
        window.click(format!("proofread-plugin-switch-page/{id}"), cx);
    }
    window.render_frame(cx);
}

#[allow(dead_code)]
pub fn approve_plugin(window: &mut Window, cx: &mut App, id: &str) {
    load_plugin(window, cx, id);
    close_settings(window, cx);
}

/// Whether turning a plugin off has to ask first, because the review uses it.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Yes,
    No,
}

/// From the band it has beside the review.
#[allow(dead_code)]
#[track_caller]
pub fn turn_off_from_band(window: &mut Window, cx: &mut App, id: &str, asked: Asked) {
    window.click(format!("proofread-plugin-turn-off/{id}"), cx);
    confirm_turning_off(window, cx, asked);
}

#[allow(dead_code)]
#[track_caller]
pub fn turn_off_on_page(window: &mut Window, cx: &mut App, id: &str, asked: Asked) {
    open_plugin_page(window, cx, id);
    window.click(format!("proofread-plugin-switch-page/{id}"), cx);
    confirm_turning_off(window, cx, asked);
}

#[track_caller]
fn confirm_turning_off(window: &mut Window, cx: &mut App, asked: Asked) {
    window.render_frame(cx);
    window.render_frame(cx);
    let question = window
        .try_find("proofread-plugin-question")
        .map(|question| question.label().unwrap_or_default().to_owned());
    assert_eq!(question.is_some(), asked == Asked::Yes, "{question:?}");
    if question.is_some() {
        window.click("proofread-plugin-question-confirm", cx);
        window.render_frame(cx);
    }
    if window.try_find("proofread-settings-pages").is_some() {
        close_settings(window, cx);
    }
}

/// Drags over the whole of the element `id` and copies what that selects.
#[allow(dead_code)]
pub fn copy_by_dragging_over(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    id: &str,
) -> Option<String> {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let area = window.find(id.to_owned()).bounds();
        let inset = gpui_kit::px(2.);
        window.drag(
            gpui_kit::point(area.left() + inset, area.top() + inset),
            gpui_kit::point(area.right() - inset, area.bottom() - inset),
            cx,
        );
        window.press("secondary-c", cx);
    })
    .expect("drag over the words and copy them");
    cx.read_from_clipboard().and_then(|item| item.text())
}
