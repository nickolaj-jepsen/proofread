//! The controls above the diff: where the reviewer is and how the diff is read.
//!
//! A review that has its file list beside the diff has no bar. Its controls
//! stand in the empty end of the review header's second line
//! ([`ReviewDetail::header_controls`]), so the diff starts right under the
//! header, and what belongs to one file (its path, its counts, its changes and
//! the steps between them) is in that file's own header, which stays in view
//! while the file is read. A commit, and a window too narrow for a list, have no
//! such line and keep one slim bar.
//!
//! What a command just said is a line above the diff wherever the controls are.
//! Each is drawn only while there is something to say.

use super::*;

impl ReviewDetail {
    /// The controls the review header holds while the file list is beside the
    /// diff, or nothing while they are in the bar or there is no diff to read.
    pub fn header_controls(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        if !self.controls_in_header() || self.pending.is_some() || self.error.is_some() {
            return None;
        }
        let nav = self.nav_state().filter(|nav| nav.file_count > 0)?;
        let note = self.crossing_note().map(|note| Self::change_note(note, cx));
        let totals = self
            .change_totals()
            .map(|totals| Self::render_totals(totals, cx));
        Some(
            div()
                .id("proofread-review-controls")
                .role(Role::Group)
                .test_support()
                .aria_label("Reading")
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_x_2()
                .gap_y_1()
                .text_size(proofread_theme::SMALL)
                .text_color(cx.theme().muted_foreground)
                .children(note)
                .children(totals)
                .child(Self::file_indicator(&nav))
                .children(self.render_follow_control(cx))
                .children(self.render_comparison_tools(cx))
                .child(self.render_view_menu(cx))
                .children(self.finding_menu(cx))
                .into_any_element(),
        )
    }

    /// Whether the review header holds the controls: a review whose file list
    /// is beside the diff.
    fn controls_in_header(&self) -> bool {
        self.files_listed && self.narrow.is_none()
    }

    /// What stands between the header and the diff: the bar, where the header
    /// does not hold its controls, and what the last command said. Nothing at
    /// all in a review with nothing to say.
    pub(super) fn render_bar(
        &self,
        nav: NavState,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let in_header = self.controls_in_header();
        let row = (!in_header).then(|| self.render_bar_row(&nav, cx));
        let muted = cx.theme().muted_foreground;
        let said = |id: &'static str, words: String| {
            div()
                .id(id)
                .role(Role::Status)
                .test_support()
                .aria_label(words.clone())
                .px_3()
                .py_0p5()
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(words)
        };
        // A status is said in full on a line that wraps, never cut to fit
        // beside the controls.
        let mut lines = Vec::new();
        // What the last finding command said, and the last thread command.
        lines.extend(
            self.notice
                .clone()
                .map(|notice| said("proofread-finding-notice", notice)),
        );
        lines.extend(
            self.thread_note
                .clone()
                .map(|note| said("proofread-thread-notice", note)),
        );
        // Which mode is on screen while the reviewer's Split is held back for
        // the window's width, so the choice and the diff never seem to disagree.
        lines.extend(
            self.split_note()
                .map(|note| said("proofread-diff-layout-note", note.to_owned())),
        );
        let crossed = self
            .crossing_note()
            .filter(|_| !in_header)
            .map(|note| div().px_3().py_0p5().child(Self::change_note(note, cx)));
        if row.is_none() && crossed.is_none() && lines.is_empty() {
            return None;
        }
        Some(
            div()
                .id("proofread-detail-caption")
                .test_support()
                .flex_shrink_0()
                .flex()
                .flex_col()
                // The bar sits on the boards' panel surface, a step off the diff.
                .bg(proofread_theme::look(cx).panel)
                .border_b_1()
                .border_color(cx.theme().border)
                .children(row)
                .children(crossed)
                .children(lines)
                .into_any_element(),
        )
    }

    /// The bar's one row of controls.
    fn render_bar_row(&self, nav: &NavState, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = div()
            .id("proofread-detail-caption-row")
            .flex_shrink_0()
            .min_h_9()
            .px_2()
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .text_size(proofread_theme::SMALL)
            .text_color(cx.theme().muted_foreground);
        if let Some(bar) = &self.narrow {
            // Its menu holds what there is no room for, the View choices too.
            return row
                .children(self.render_narrow_controls(bar, nav, cx))
                .child(div().flex_1())
                .children(self.finding_menu(cx));
        }
        row.child(
            // The file picker is the way to any file by name where no list is
            // beside the diff.
            Button::new("proofread-files-open")
                .small()
                .ghost()
                .flex_shrink_0()
                .label("Files…")
                .accessibility_label("Go to file…")
                .tooltip_with_action(
                    "Go to a changed file by name",
                    &GoToFile,
                    Some(WORKSPACE_KEY_CONTEXT),
                )
                .on_click(|_, window, cx| {
                    window.dispatch_action(GoToFile.boxed_clone(), cx);
                }),
        )
        .child(nav_button(
            "proofread-previous-file",
            IconName::ChevronLeft,
            "Previous file",
            &ShowPreviousFile,
            nav.file > 1,
            cx.listener(|this, _, _, cx| this.show_previous_file(cx)),
        ))
        .child(nav_button(
            "proofread-next-file",
            IconName::ChevronRight,
            "Next file",
            &ShowNextFile,
            nav.file < nav.file_count,
            cx.listener(|this, _, _, cx| this.show_next_file(cx)),
        ))
        .child(Self::file_indicator(nav))
        .child(div().flex_1())
        .children(self.render_follow_control(cx))
        .children(self.render_comparison_tools(cx))
        .child(self.render_view_menu(cx))
        .children(self.finding_menu(cx))
    }

    /// Which of the files the reading position is at.
    fn file_indicator(nav: &NavState) -> impl IntoElement {
        let label = format!("File {} of {}", nav.file, nav.file_count);
        div()
            .id("proofread-file-indicator")
            .role(Role::Status)
            .test_support()
            .aria_label(label.clone())
            .flex_shrink_0()
            .child(label)
    }

    /// The lines the whole review adds and removes. How many files it changes is
    /// beside it, in the file position.
    fn render_totals(totals: ChangeTotals, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("proofread-diff-totals")
            .role(Role::Group)
            .test_support()
            .aria_label(totals.sentence())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_color(theme.success)
                    .child(format!("+{}", totals.added)),
            )
            .child(
                div()
                    .text_color(theme.danger)
                    .child(format!("\u{2212}{}", totals.removed)),
            )
    }

    /// What the last change step did when it left a file, or found no further
    /// change to go to. A step inside a file moves the mark and says nothing.
    fn crossing_note(&self) -> Option<&'static str> {
        Some(match self.crossed? {
            Crossing::Next => "Moved to the next file",
            Crossing::Previous => "Moved to the previous file",
            Crossing::PastLast => "This is the last change of the review",
            Crossing::BeforeFirst => "This is the first change of the review",
        })
    }

    fn change_note(note: &'static str, cx: &App) -> impl IntoElement + use<> {
        div()
            .id("proofread-change-note")
            .role(Role::Status)
            .test_support()
            .aria_label(note)
            .flex_shrink_0()
            .text_size(proofread_theme::SMALL)
            .text_color(cx.theme().foreground)
            .child(note)
    }

    /// The Finding menu, where the comparison on screen takes findings.
    fn finding_menu(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        self.findings
            .is_some()
            .then(|| Self::render_finding_menu(cx.entity(), self.owner.clone()).into_any_element())
    }

    /// The View menu: how the files are shown and how the diff is laid out.
    /// Each choice is an item, the chosen one checked. They are set once and
    /// read past, so they take one button and not a row of switches.
    fn render_view_menu(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let detail = cx.entity();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let room = self.room_for_split;
        let continuous_scroll = self.follows_scroll();
        // The name says what is chosen, as the switches' checked buttons do.
        let mut name = String::from("View");
        if continuous_scroll {
            name.push_str(if single {
                " · Single file"
            } else {
                " · Continuous"
            });
        }
        name.push_str(if split { " · Split" } else { " · Unified" });
        let tooltip = if continuous_scroll {
            "How files are shown and the diff layout"
        } else {
            "The diff layout"
        };
        Button::new("proofread-diff-view-menu")
            .small()
            .ghost()
            .flex_shrink_0()
            .label("View")
            .dropdown_caret(true)
            .accessibility_label(name)
            .tooltip(tooltip)
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, cx| {
                let heading = |name: &str, action: &dyn gpui_kit::Action| match key_text(action, cx)
                {
                    Some(key) => format!("{name} · {key}"),
                    None => name.to_owned(),
                };
                let choose_files = |single_file: bool| {
                    let detail = detail.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |detail, cx| detail.choose_files_view(single_file, cx));
                    }
                };
                let choose_layout = |split: bool| {
                    let detail = detail.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |detail, cx| detail.choose_diff_layout(split, cx));
                    }
                };
                let mut menu = menu;
                if continuous_scroll {
                    menu = menu
                        .label(heading("How files are shown", &SwitchFilesView))
                        .item(
                            PopupMenuItem::new("Continuous")
                                .checked(!single)
                                .on_click(choose_files(false)),
                        )
                        .item(
                            PopupMenuItem::new("Single file")
                                .checked(single)
                                .on_click(choose_files(true)),
                        )
                        .separator();
                }
                menu.label(heading("Diff layout", &SwitchDiffLayout))
                    .item(
                        PopupMenuItem::new("Unified")
                            .checked(!split)
                            .on_click(choose_layout(false)),
                    )
                    .item(
                        PopupMenuItem::new(if room {
                            "Split"
                        } else {
                            "Split, when the window is wider"
                        })
                        .checked(split)
                        .on_click(choose_layout(true)),
                    )
            })
            .into_any_element()
    }
}

/// One compact icon button with an accessible name and tooltip.
fn nav_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    action: &'static dyn gpui_kit::Action,
    enabled: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .icon(Icon::new(icon))
        .small()
        .ghost()
        .accessibility_label(label)
        .tooltip_with_action(label, action, Some(DETAIL_KEY_CONTEXT))
        .disabled(!enabled)
        .on_click(on_click)
}
