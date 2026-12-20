use gpui_kit::component::menu::PopupMenu;

use super::tool_controls::OPEN_IN_EDITOR;
use super::*;

/// What a window too narrow for the list column says of the review in the
/// lists' menu.
#[derive(Clone, Debug, Default)]
pub struct NarrowBar {
    pub follow: (String, Option<String>),
    /// Why the file cannot be opened in an editor.
    pub editor_unavailable: Option<String>,
    pub details: Vec<String>,
}

impl ReviewDetail {
    /// The rest of the lists' menu in a window with no list column: what the row
    /// has no room for.
    pub fn narrow_items(
        &self,
        bar: NarrowBar,
        view_in_row: bool,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu) -> PopupMenu + 'static + use<> {
        let detail = cx.entity();
        let owner = self.owner.clone();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let hide_whitespace = self.choices.hide_whitespace;
        let split_name = self.split_name();
        let continuous_scroll = self.follows_scroll();
        let compare = self.compare;
        let NarrowBar {
            follow: (follow_name, follow_unavailable),
            editor_unavailable,
            details,
        } = bar;
        let follow_event = if self.follow.is_some_and(|control| control.following) {
            DetailEvent::ReturnToReview
        } else {
            DetailEvent::FollowFile(None)
        };
        let totals = self.change_totals().map(|totals| {
            format!(
                "+{} \u{2212}{} \u{b7} {} file{}",
                totals.added,
                totals.removed,
                totals.files,
                if totals.files == 1 { "" } else { "s" }
            )
        });
        move |menu| {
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
            let mut menu = menu.separator();
            if !view_in_row {
                if continuous_scroll {
                    menu = menu
                        .item(
                            PopupMenuItem::new("Continuous")
                                .checked(!single)
                                .on_click(choose_files(false)),
                        )
                        .item(
                            PopupMenuItem::new("Single file")
                                .checked(single)
                                .on_click(choose_files(true)),
                        );
                }
                menu = menu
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
                    .item(
                        PopupMenuItem::new("Hide whitespace changes")
                            .checked(hide_whitespace)
                            .on_click(choose_whitespace),
                    )
                    .separator();
                if let Some(mode) = compare {
                    menu = super::bar::compare_items(menu, mode, &detail, &owner).separator();
                }
            }
            for (name, unavailable, event) in [
                (
                    follow_name.as_str(),
                    &follow_unavailable,
                    follow_event.clone(),
                ),
                (
                    OPEN_IN_EDITOR,
                    &editor_unavailable,
                    DetailEvent::OpenInEditor,
                ),
            ] {
                menu = match unavailable {
                    None => menu.item(PopupMenuItem::new(name.to_owned()).on_click({
                        let detail = detail.clone();
                        let owner = owner.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            detail.update(cx, |_, cx| {
                                cx.emit(DetailAsk {
                                    review: owner.clone(),
                                    event: event.clone(),
                                })
                            });
                        }
                    })),
                    Some(reason) => {
                        let words = format!("{name}: {reason}");
                        let shown = match event {
                            DetailEvent::OpenInEditor => "proofread-narrow-no-editor",
                            _ => "proofread-narrow-no-follow",
                        };
                        menu.item(
                            PopupMenuItem::element(move |_, _| cut_short(shown, words.clone()))
                                .disabled(true),
                        )
                    }
                };
            }
            if let Some(totals) = &totals {
                let totals = totals.clone();
                menu = menu.separator().item(PopupMenuItem::element(move |_, _| {
                    div()
                        .id("proofread-narrow-totals")
                        .role(Role::MenuItem)
                        .test_support()
                        .aria_label(totals.clone())
                        .child(totals.clone())
                }));
            }
            if !details.is_empty() {
                menu = menu.separator();
                for (index, line) in details.iter().enumerate() {
                    let line = line.clone();
                    menu = menu.item(PopupMenuItem::element(move |_, _| {
                        cut_short(format!("proofread-narrow-detail/{index}"), line.clone())
                    }));
                }
            }
            menu
        }
    }
}

/// One line of a menu, whose whole text is in its tooltip.
fn cut_short(id: impl Into<gpui_kit::ElementId>, words: String) -> impl IntoElement {
    let tip = words.clone();
    div()
        .id(id)
        .role(Role::MenuItem)
        .test_support()
        .aria_label(words.clone())
        .max_w(rems(22.))
        .truncate()
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .child(words)
}
