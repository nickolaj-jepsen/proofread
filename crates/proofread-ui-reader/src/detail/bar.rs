use gpui_kit::component::menu::PopupMenu;

use super::*;

/// What the window's row has room for beside its tabs and its main button.
#[derive(Clone, Copy, Debug)]
pub struct HeaderRoom {
    pub labels: bool,
    pub position: bool,
    pub totals: bool,
}

impl ReviewDetail {
    pub fn header_controls(
        &self,
        room: HeaderRoom,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        if self.narrow.is_some() || self.pending.is_some() {
            return None;
        }
        let nav = self
            .nav_state()
            .filter(|nav| nav.file_count > 0 && self.error.is_none());
        let Some(nav) = nav else {
            // A mode that could not be read still needs the way to the other one.
            return self.compare.map(|_| self.render_view_menu(cx));
        };
        let note = self.crossing_note().map(|note| Self::change_note(note, cx));
        let totals = self
            .change_totals()
            .filter(|_| room.totals)
            .map(|totals| Self::render_totals(totals, cx));
        Some(
            div()
                .id("proofread-review-controls")
                .role(Role::Group)
                .test_support()
                .aria_label("Reading")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .text_size(proofread_theme::SMALL)
                .text_color(cx.theme().muted_foreground)
                .children(note)
                .children(room.position.then(|| Self::file_indicator(&nav)))
                .children(totals)
                .children(self.render_return_to_review(cx))
                .children(self.render_editor_control(cx))
                .children(self.render_comparison_tools(cx))
                .child(self.render_view_menu(cx))
                .children(self.finding_button(room.labels, cx))
                .into_any_element(),
        )
    }

    pub(super) fn render_bar(
        &self,
        nav: NavState,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let row = self
            .narrow
            .as_ref()
            .map(|bar| self.render_bar_row(bar, &nav, cx));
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
        let crossed = self.crossing_note().filter(|_| row.is_some()).map(|note| {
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

    fn render_bar_row(
        &self,
        bar: &NarrowBar,
        nav: &NavState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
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
            .text_color(cx.theme().muted_foreground)
            .children(self.render_narrow_controls(bar, nav, cx))
            .child(div().flex_1())
            .children(self.finding_button(true, cx))
    }

    /// The totals beside it complete the fact: `2 of 6 files +82 −21`.
    fn file_indicator(nav: &NavState) -> impl IntoElement + use<> {
        let label = format!("File {} of {}", nav.file, nav.file_count);
        let s = if nav.file_count == 1 { "" } else { "s" };
        let shown = format!("{} of {} file{s}", nav.file, nav.file_count);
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

    fn finding_button(
        &self,
        labelled: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        self.findings.is_some().then(|| {
            Self::render_finding_button(cx.entity(), self.owner.clone(), labelled)
                .into_any_element()
        })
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
        if let Some(mode) = self.compare {
            name.push_str(" · ");
            name.push_str(mode.label());
        }
        let compare = self.compare;
        let owner = self.owner.clone();
        let unified_for_now = self.split_note();
        if let Some(note) = unified_for_now {
            name.push_str(" · ");
            name.push_str(note);
        }
        let tooltip = match unified_for_now {
            Some(note) => note,
            None if compare.is_some() => {
                "How files are shown, the diff layout, whitespace and what it is compared with"
            }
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
                let menu = menu
                    .label(heading("Diff layout", &SwitchDiffLayout))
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
                    );
                match compare {
                    Some(mode) => compare_items(
                        menu.separator().label("Compare with"),
                        mode,
                        &detail,
                        &owner,
                    ),
                    None => menu,
                }
            })
            .into_any_element()
    }
}

/// The two ways to read a branch against its target.
pub(super) fn compare_items(
    menu: PopupMenu,
    chosen: BranchComparisonMode,
    detail: &Entity<ReviewDetail>,
    owner: &Option<ReviewKey>,
) -> PopupMenu {
    [
        BranchComparisonMode::MergeBase,
        BranchComparisonMode::TipToTip,
    ]
    .into_iter()
    .fold(menu, |menu, mode| {
        let detail = detail.clone();
        let owner = owner.clone();
        menu.item(
            PopupMenuItem::new(mode.label())
                .checked(mode == chosen)
                .on_click(move |_, _, cx| {
                    let owner = owner.clone();
                    detail.update(cx, |_, cx| {
                        cx.emit(DetailAsk {
                            review: owner,
                            event: DetailEvent::Compare(mode),
                        })
                    });
                }),
        )
    })
}
