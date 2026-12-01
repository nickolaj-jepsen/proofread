//! Native observations and physical input helpers shared by the integration tests.
pub mod github;
pub mod plugins;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, MouseButton, Role, TestAppContext, Window};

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

/// Start choosing the two branches of a review: the sidebar's button, or the
/// palette's command when a review is open and has collapsed the sidebar.
#[allow(dead_code)]
pub fn start_comparison(window: &mut Window, cx: &mut App) {
    if window
        .try_find("proofread-sidebar-compare-branches")
        .is_some()
    {
        window.click("proofread-sidebar-compare-branches", cx);
    } else {
        run_command(window, cx, "compare branches");
    }
}

/// Whether a repository is open and a comparison can be started: the sidebar's
/// button, or, when a resumed review has collapsed the sidebar, the review.
#[allow(dead_code)]
pub fn can_compare(window: &Window) -> bool {
    window
        .try_find("proofread-sidebar-compare-branches")
        .is_some()
        || window.try_find("proofread-branch-review").is_some()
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

/// Whether the sidebar's All commits row is the selected one: no ref is being
/// inspected.
#[allow(dead_code)]
pub fn all_commits_selected(window: &Window) -> bool {
    window
        .try_find("proofread-sidebar-all-commits")
        .is_some_and(|row| row.selected() == Some(true))
}

/// Choose an entry of the diff bar's Finding menu as a reviewer does: 0 writes
/// on the selected line, 1 on the file, 2 on the whole change (which has no key).
#[allow(dead_code)]
pub fn finding_menu(window: &mut Window, cx: &mut App, index: usize) {
    window.render_frame(cx);
    window.click("proofread-finding-menu", cx);
    window.render_frame(cx);
    window.within("popup-menu").click(index, cx);
    window.render_frame(cx);
}

/// Read one file at a time, as a reviewer does: the "Single file" choice of
/// the diff bar.
#[allow(dead_code)]
pub fn read_single_file(window: &mut Window, cx: &mut App) {
    window.click("proofread-files-view-single", cx);
    window.render_frame(cx);
}

/// Read every file in one scroll: the "Continuous" choice of the diff bar.
#[allow(dead_code)]
pub fn read_continuously(window: &mut Window, cx: &mut App) {
    window.click("proofread-files-view-continuous", cx);
    window.render_frame(cx);
}

/// Whether the diff bar's button `choice_id` is the chosen one of its switch.
#[allow(dead_code)]
pub fn is_chosen(window: &Window, choice_id: &str) -> bool {
    window
        .try_find(choice_id.to_owned())
        .is_some_and(|button| button.checked() == Some(true))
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
    window.click_at(
        "proofread-detail-caption",
        gpui_kit::point(gpui_kit::px(2.), gpui_kit::px(2.)),
        cx,
    );
}
