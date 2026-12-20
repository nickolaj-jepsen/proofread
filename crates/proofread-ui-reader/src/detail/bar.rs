use super::*;

impl ReviewDetail {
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
                .child(Self::file_indicator(&nav, true))
                .children(totals)
                .children(self.render_return_to_review(cx))
                .children(self.render_editor_control(cx))
                .children(self.render_comparison_tools(cx))
                .child(self.render_view_menu(cx))
                .children(self.finding_menu(cx))
                .into_any_element(),
        )
    }

    fn controls_in_header(&self) -> bool {
        self.files_listed && self.narrow.is_none()
    }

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
                .px(proofread_theme::INSET)
                .py_0p5()
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(words)
        };
        let mut lines = Vec::new();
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
        lines.extend(
            self.editor_note()
                .map(|note| said("proofread-editor-note", note)),
        );
        lines.extend(
            self.split_notice
                .map(|note| said("proofread-split-notice", note.to_owned())),
        );
        let crossed = self.crossing_note().filter(|_| !in_header).map(|note| {
            div()
                .px(proofread_theme::INSET)
                .py_0p5()
                .child(Self::change_note(note, cx))
        });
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
                .bg(proofread_theme::look(cx).panel)
                .border_b_1()
                .border_color(cx.theme().border)
                .children(row)
                .children(crossed)
                .children(lines)
                .into_any_element(),
        )
    }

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
            return row
                .children(self.render_narrow_controls(bar, nav, cx))
                .child(div().flex_1())
                .children(self.finding_menu(cx));
        }
        row.child(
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
        .child(Self::file_indicator(nav, false))
        .child(div().flex_1())
        .children(self.render_return_to_review(cx))
        .children(self.render_editor_control(cx))
        .children(self.render_comparison_tools(cx))
        .child(self.render_view_menu(cx))
        .children(self.finding_menu(cx))
    }

    /// With `totals` beside it the two read as one fact: `2 of 6 files +82 −21`.
    fn file_indicator(nav: &NavState, totals: bool) -> impl IntoElement {
        let label = format!("File {} of {}", nav.file, nav.file_count);
        let shown = if totals {
            let s = if nav.file_count == 1 { "" } else { "s" };
            format!("{} of {} file{s}", nav.file, nav.file_count)
        } else {
            label.clone()
        };
        div()
            .id("proofread-file-indicator")
            .role(Role::Status)
            .test_support()
            .aria_label(label)
            .flex_shrink_0()
            .child(shown)
    }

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

    fn finding_menu(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        self.findings
            .is_some()
            .then(|| Self::render_finding_menu(cx.entity(), self.owner.clone()).into_any_element())
    }

    fn render_view_menu(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let detail = cx.entity();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let split_name = self.split_name();
        let continuous_scroll = self.follows_scroll();
        let mut name = String::from("View");
        if continuous_scroll {
            name.push_str(if single {
                " · Single file"
            } else {
                " · Continuous"
            });
        }
        name.push_str(if split { " · Split" } else { " · Unified" });
        let hide_whitespace = self.choices.hide_whitespace;
        if hide_whitespace {
            name.push_str(" · Whitespace hidden");
        }
        let unified_for_now = self.split_note();
        if let Some(note) = unified_for_now {
            name.push_str(" · ");
            name.push_str(note);
        }
        let tooltip = match unified_for_now {
            Some(note) => note,
            None if continuous_scroll => "How files are shown, the diff layout and whitespace",
            None => "The diff layout and whitespace",
        };
        Button::new("proofread-diff-view-menu")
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
                let choose_whitespace = {
                    let detail = detail.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |detail, cx| {
                            detail.choose_whitespace(!hide_whitespace, cx)
                        });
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
                        PopupMenuItem::new(split_name)
                            .checked(split)
                            .on_click(choose_layout(true)),
                    )
                    .separator()
                    .label(heading("Whitespace", &SwitchWhitespace))
                    .item(
                        PopupMenuItem::new("Hide whitespace changes")
                            .checked(hide_whitespace)
                            .on_click(choose_whitespace),
                    )
            })
            .into_any_element()
    }
}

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
