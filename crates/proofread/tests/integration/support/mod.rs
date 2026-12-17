//! Native observations and physical input helpers shared by the integration tests.
pub mod painted;
pub mod plugins;

use std::future::Future as _;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, MouseButton, Role, TestAppContext, Window,
};
use proofread::{ExtensionSources, Proofread, StateStore};

/// Which of `proofread`'s entry points a test opens the production window
/// through.
#[allow(dead_code)]
pub enum Entry {
    /// `proofread::open`: plugins from the environment, no workspace state.
    Default,
    /// `proofread::open_with`: these extension sources, no workspace state.
    Sources(ExtensionSources),
    /// `proofread::open_with_state`: these sources and this workspace state.
    State(ExtensionSources, Option<StateStore>),
    /// `proofread::open_without_state_directory`: a host that names no state
    /// directory.
    NoStateDirectory(ExtensionSources),
    /// `proofread::open_with_repository`: these sources and this state, with
    /// this repository named on the command line.
    Repository(ExtensionSources, Option<StateStore>, std::path::PathBuf),
}

/// Open the production window through `entry`, as the application does, and
/// settle until it is open: the window opens on a later turn of the loop, so
/// the queued work runs before the handle and the view are returned.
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

/// Settle until a window `opening` started is open, and return it.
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

/// An element's accessible name: its label or, for a `Label` node without
/// one, its value. The Kit names a diff's source line by its value, so a
/// line's text is its name as a control's label is.
pub fn name(element: &ElementSnapshot) -> Option<&str> {
    element.label().or_else(|| {
        (element.role() == Some(Role::Label))
            .then(|| element.value())
            .flatten()
    })
}

/// Every element whose accessible name is exactly `name`, drawn or not, in the
/// order of `elements`: a control by its label, a diff line by its text.
/// Whether an element, by its id path, is in the copy of a file's header the
/// diff pins over the top of the viewport, rather than in the scroll.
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

/// Run a command from the palette as a reviewer does: open the palette with the
/// Commands control, type a few words of the command's name, press Enter. The
/// command runs in the keypress.
///
/// The control, not Ctrl+K: a test that has just closed a dialog or removed the
/// control that held the keyboard has nothing focused yet, where a reviewer's
/// keypress comes a moment later. Ctrl+K has tests of its own.
#[allow(dead_code)]
pub fn run_command(window: &mut Window, cx: &mut App, name: &str) {
    window.click("proofread-commands", cx);
    window.render_frame(cx);
    window.input(name, cx);
    window.render_frame(cx);
    window.press("enter", cx);
}

/// Start choosing the two branches of a review, as a reviewer does: the title
/// bar's review picker, and its "Compare any two branches…" row.
#[allow(dead_code)]
pub fn start_comparison(window: &mut Window, cx: &mut App) {
    window.click("proofread-review-switch", cx);
    window.render_frame(cx);
    window.click("proofread-review-start/branches", cx);
}

/// Whether a repository is open and a comparison can be started: the title bar
/// names the repository, or a resumed review is on screen.
#[allow(dead_code)]
pub fn can_compare(window: &Window) -> bool {
    window.try_find("proofread-titlebar-repository").is_some()
        || window.try_find("proofread-branch-title").is_some()
}

/// The accessible name of the palette's row `id` once `query` is typed, or
/// `None` when the palette does not list it. The palette is opened and closed
/// again, so what was focused is focused after.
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

/// [`run_command`] in a window update of its own, for a test that holds the
/// handle and not the window.
#[allow(dead_code)]
pub fn run_command_via(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    cx.update_window(handle, |_, window, cx| run_command(window, cx, name))
        .expect("run a command from the palette");
}

/// The id of the Review menu's row the menu highlights, when one is.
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

/// The review picker's rows of reviews started on this device, in the order
/// they are drawn: each row's identity as the picker names it, and the row's
/// accessible name.
///
/// A test reads a row off the screen rather than spelling out how the picker
/// makes an identity, so the identity can name the whole review — the
/// repository it was read in as well as its branches — without every test
/// following it.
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

/// The identity the review picker draws the one row whose accessible name
/// starts with `words` under; `None` when it lists no such row.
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

/// Choose the review picker's row whose accessible name starts with `words`,
/// as a reviewer does.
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

/// Whether the sidebar's worktree row of that name is the selected one: the
/// checkout the window is showing.
#[allow(dead_code)]
pub fn worktree_is_current(window: &Window, name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-worktree/{name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

/// Whether the sidebar marks that full reference name (`refs/heads/topic`,
/// `refs/remotes/origin/topic`) as the history being shown.
#[allow(dead_code)]
pub fn is_inspecting(window: &Window, full_name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-ref/{full_name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

/// Whether the sidebar marks no reference: nothing has been revealed from it and
/// no reference is inspected. The worktree row of this window is always marked,
/// and is the only row exempt. False when the sidebar's rows are not rendered,
/// so the answer never rests on an absent sidebar.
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

/// Choose an entry of the Finding menu as a reviewer does: 0 writes
/// on the selected line, 1 on the file, 2 on the whole change (which has no key).
#[allow(dead_code)]
pub fn finding_menu(window: &mut Window, cx: &mut App, index: usize) {
    window.render_frame(cx);
    window.click("proofread-finding-menu", cx);
    window.render_frame(cx);
    window.within("popup-menu").click(index, cx);
    window.render_frame(cx);
}

/// Bring back the sidebar that a repository view narrower than about 1100 px
/// collapses, as a reviewer does with Ctrl+B.
#[allow(dead_code)]
pub fn show_sidebar(window: &mut Window, cx: &mut App) {
    let shown = window
        .try_find("proofread-sidebar")
        .is_some_and(|sidebar| sidebar.visible() && sidebar.bounds().size.width > gpui_kit::px(1.));
    if !shown {
        window.press("ctrl-b", cx);
        window.render_frame(cx);
    }
}

/// The words of a View menu choice, by the name a test gives it.
#[allow(dead_code)]
fn choice_words(choice_id: &str) -> &'static str {
    match choice_id {
        "proofread-files-view-continuous" => "Continuous",
        "proofread-files-view-single" => "Single file",
        "proofread-diff-layout-unified" => "Unified",
        "proofread-diff-layout-split" => "Split",
        other => panic!("not a choice of the View menu: {other}"),
    }
}

/// Choose how the diff is read as a reviewer does, in the View menu. The menu
/// closes when the update that chose is over: park before the next key or click.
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

/// The header of the file the reading position is at, by the status that says
/// which of its changes is the current one: its id and its words. A file with
/// no changed lines has none.
fn current_change(window: &Window) -> Option<(String, String)> {
    window.elements().into_iter().find_map(|element| {
        let path = match element.path().last()? {
            gpui_kit::ElementId::Name(name) => name.strip_prefix("proofread-file-change/")?,
            _ => return None,
        };
        (element.role() == Some(Role::Status))
            .then(|| Some((path.to_owned(), element.label()?.to_owned())))?
    })
}

/// Which change of its file the reviewer is on ("Change 2 of 3"), as the header
/// of the file being read says it.
#[allow(dead_code)]
pub fn change_indicator(window: &Window) -> Option<String> {
    current_change(window).map(|(_, words)| words)
}

/// The file the reading position is at and everything its header says of the
/// change: its path (or both of a rename), the kind of change, what a change
/// with no text means and why there is none.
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

/// The path of the file being read: the one whose header is drawn in the diff
/// and says it is current, or the one the notice of a file with no text names.
#[allow(dead_code)]
pub fn read_path(window: &Window) -> Option<String> {
    window
        .try_find("proofread-selected-path")
        .and_then(|path| path.label().map(str::to_owned))
        .or_else(|| current_change(window).map(|(path, _)| path))
}

/// Go to the next change with the pointer: the control in the header of the
/// file being read.
#[allow(dead_code)]
pub fn click_next_change(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    let (path, _) = current_change(window).expect("a file with changes is being read");
    let step = format!("Next change in {path}");
    let body = window.find("diff-body").bounds();
    // While the header is pinned, its own row may still be laid out above the
    // diff: the one a reviewer sees is inside it.
    let center = window
        .find_all_by_label(&step)
        .into_iter()
        .map(|button| button.bounds().center())
        .rfind(|center| body.contains(center))
        .unwrap_or_else(|| panic!("`{step}` is on screen"));
    window.pointer_move(center, None, cx);
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
    window.render_frame(cx);
}

/// Read one file at a time, as a reviewer does: the "Single file" choice of
/// the View menu.
#[allow(dead_code)]
pub fn read_single_file(window: &mut Window, cx: &mut App) {
    choose_reading(window, cx, "proofread-files-view-single");
}

/// Read every file in one scroll: the "Continuous" choice of the View menu.
#[allow(dead_code)]
pub fn read_continuously(window: &mut Window, cx: &mut App) {
    choose_reading(window, cx, "proofread-files-view-continuous");
}

/// Whether `choice_id` is what the View menu has chosen: the menu's name says
/// it.
#[allow(dead_code)]
pub fn is_chosen(window: &Window, choice_id: &str) -> bool {
    let words = choice_words(choice_id);
    window
        .try_find("proofread-diff-view-menu")
        .and_then(|menu| menu.label().map(str::to_owned))
        .is_some_and(|label| label.split(" · ").skip(1).any(|part| part == words))
}

/// Put the keyboard in the Finish review panel's summary field, as a reviewer
/// does: click it. The panel keeps the keyboard itself when it opens, so that
/// `1`, `2` and `3` choose a verdict.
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

/// Open the list column's tab `index` as a reviewer does: click it. 0 is Files,
/// 1 Findings, 2 Threads.
#[allow(dead_code)]
pub fn open_list_tab(window: &mut Window, cx: &mut App, index: usize) {
    window.render_frame(cx);
    window.within("proofread-list-tabs").click(index, cx);
    window.render_frame(cx);
}

/// The Findings list, opened as a reviewer opens it: its tab beside the diff, or
/// the Findings button of the diff bar where the window has no list column (the
/// list then opens over the diff).
#[allow(dead_code)]
pub fn show_findings(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    if window.try_find("proofread-narrow-findings").is_some() {
        window.click("proofread-narrow-findings", cx);
        window.render_frame(cx);
    } else {
        open_list_tab(window, cx, 1);
    }
}

/// The Threads list, opened the same way.
#[allow(dead_code)]
pub fn show_threads(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    if window.try_find("proofread-narrow-threads").is_some() {
        window.click("proofread-narrow-threads", cx);
        window.render_frame(cx);
    } else {
        open_list_tab(window, cx, 2);
    }
}

/// The Commits tab of a local branch review, which has no Threads tab before
/// it.
#[allow(dead_code)]
pub fn show_commits(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 2);
}

/// The Files tab, opened.
#[allow(dead_code)]
pub fn show_files_tab(window: &mut Window, cx: &mut App) {
    open_list_tab(window, cx, 0);
}

/// [`open_list_tab`] in the window `handle`, and let what the click started
/// settle.
#[allow(dead_code)]
pub fn open_list_tab_in(cx: &mut TestAppContext, handle: AnyWindowHandle, index: usize) {
    cx.update_window(handle, |_, window, cx| open_list_tab(window, cx, index))
        .expect("open the tab");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Open the Files tab as a reviewer does and wait until no other view of the
/// list column is showing: with coverage Off the Files tab has no footer to
/// wait for, so what settles is the other views being gone.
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

/// Remove a finding as a reviewer does: through the menu on its card.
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
/// (`is_empty`, `all`) would pass on nothing. The readers below refuse to read
/// unless the Findings list is the one showing.
#[allow(dead_code)]
pub fn assert_findings_tab_is_showing(window: &Window) {
    assert!(
        window.try_find("proofread-findings-tab").is_some(),
        "the Findings tab must be showing to read its rows"
    );
}

/// The Findings tab's rows of saved findings as they stand on screen, top to
/// bottom: each finding's identity and the row's accessible name.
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

/// The Findings tab's rows of what is still being written, top to bottom.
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

/// What the Findings tab says of itself in the strip: "Findings · 2".
#[allow(dead_code)]
pub fn findings_tab_label(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::Tab)
        .into_iter()
        .filter_map(|tab| tab.label().map(str::to_owned))
        .find(|label| label.starts_with("Findings"))
}

/// Put the keyboard in the main area as a reviewer does where no list is beside
/// it: click the diff bar where nothing is drawn, at its top-left corner inside
/// the padding.
#[allow(dead_code)]
pub fn focus_main_area(window: &mut Window, cx: &mut App) {
    // Beside its list a review has no bar: the corner is the diff's own.
    let region = match window.try_find("proofread-detail-caption") {
        Some(_) => "proofread-detail-caption",
        None => "proofread-main-area",
    };
    window.click_at(
        region,
        gpui_kit::point(gpui_kit::px(2.), gpui_kit::px(2.)),
        cx,
    );
}

/// Run queued work until `done` holds, rendering a frame each time, for at
/// most `within`: whether it held. For reads on other threads, where the bound
/// is wall-clock.
pub fn settle_within(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    within: std::time::Duration,
    mut done: impl FnMut(&Window) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + within;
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// Wait for what a window writes after a change to reach `file`.
pub fn wait_for_file(cx: &mut TestAppContext, file: &std::path::Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && !file.exists() {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Focus the field `id` by clicking it, and type `text`.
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

/// Open the header's Comparison… popover, when it is not open: the merge base,
/// the whole ids, the base switch and the check for new revisions are in it.
pub fn open_comparison(window: &mut Window, cx: &mut gpui_kit::App) {
    if window.try_find("proofread-branch-merge-base").is_none() {
        window.render_frame(cx);
        window.click("proofread-branch-comparison", cx);
        window.render_frame(cx);
        window.render_frame(cx);
    }
}

/// Make a fixture's index and files what its `HEAD` holds.
///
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
