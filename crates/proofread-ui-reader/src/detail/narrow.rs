use gpui_kit::component::kbd::Kbd;

use super::tool_controls::OPEN_IN_EDITOR;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrowAsk {
    Findings,
    Threads,
    Commits,
    PluginRuns,
    FileFilter,
}

#[derive(Clone, Debug, Default)]
pub struct NarrowBar {
    pub findings: usize,
    pub has_threads: bool,
    pub threads: Option<usize>,
    pub has_commits: bool,
    pub filter: Option<String>,
    pub plugin_runs: String,
    pub follow: (String, Option<String>),
    /// Why the file cannot be opened in an editor.
    pub editor_unavailable: Option<String>,
    pub details: Vec<String>,
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl ReviewDetail {
    fn picker_label(&self, nav: &NavState) -> (String, String) {
        let path = self
            .selected()
            .map_or_else(String::new, |file| file.path.clone());
        let position = format!("file {}/{}", nav.file, nav.file_count);
        (
            format!("{} · {position}", base_name(&path)),
            format!("{path} · {position}"),
        )
    }

    pub(super) fn render_narrow_controls(
        &self,
        bar: &NarrowBar,
        nav: &NavState,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (picker_label, picker_name) = self.picker_label(nav);
        let owner = self.owner.clone();
        let key = proofread_keys::bound_key(&GoToFile, cx);
        let picker = div()
            .id("proofread-narrow-file")
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .flex_shrink_1()
            .child(
                Button::new("proofread-narrow-file-picker")
                    .small()
                    .outline()
                    .min_w_0()
                    .label(picker_label)
                    .accessibility_label(format!("Go to file · {picker_name}"))
                    .tooltip_with_action(
                        format!("{picker_name} · go to a changed file by name"),
                        &GoToFile,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(GoToFile.boxed_clone(), cx);
                    }),
            )
            .children(key.map(|key| {
                div()
                    .id("proofread-narrow-file-key")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(format!("Key: {}", Kbd::format(&key)))
                    .child(Kbd::new(key))
            }))
            .into_any_element();
        let counted = |id: &'static str, name: &'static str, count: Option<usize>, ask| {
            let aria = match count {
                Some(count) => format!("{name} · {count}"),
                None => name.to_owned(),
            };
            let label = match count {
                Some(count) => format!("{name} {count}"),
                None => name.to_owned(),
            };
            let owner = owner.clone();
            Button::new(id)
                .small()
                .ghost()
                .flex_shrink_0()
                .label(label)
                .accessibility_label(aria)
                .tooltip(format!("Show the review's {}", name.to_lowercase()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(DetailAsk {
                        review: owner.clone(),
                        event: DetailEvent::Narrow(ask),
                    })
                }))
                .into_any_element()
        };
        let findings = counted(
            "proofread-narrow-findings",
            "Findings",
            Some(bar.findings),
            NarrowAsk::Findings,
        );
        let threads = bar.has_threads.then(|| {
            counted(
                "proofread-narrow-threads",
                "Threads",
                bar.threads,
                NarrowAsk::Threads,
            )
        });
        [picker, findings]
            .into_iter()
            .chain(threads)
            .chain([self.render_overflow(bar, cx)])
            .collect()
    }

    fn render_overflow(&self, bar: &NarrowBar, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let detail = cx.entity();
        let owner = self.owner.clone();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let hide_whitespace = self.choices.hide_whitespace;
        let split_name = self.split_name();
        let continuous_scroll = self.follows_scroll();
        let compare = self.compare;
        let filter = bar.filter.clone();
        let plugin_runs = bar.plugin_runs.clone();
        let has_commits = bar.has_commits;
        let details = bar.details.clone();
        let (follow_name, follow_unavailable) = bar.follow.clone();
        let follow_event = if self.follow.is_some_and(|control| control.following) {
            DetailEvent::ReturnToReview
        } else {
            DetailEvent::FollowFile(None)
        };
        let editor_unavailable = bar.editor_unavailable.clone();
        let totals = self.change_totals().map(|totals| {
            format!(
                "+{} \u{2212}{} \u{b7} {} file{}",
                totals.added,
                totals.removed,
                totals.files,
                if totals.files == 1 { "" } else { "s" }
            )
        });
        let name = if has_commits {
            "More: diff switches, commits, plugin runs, follow file, open in editor, file filter, branch details"
        } else {
            "More: diff switches, plugin runs, follow file, open in editor, file filter, review details"
        };
        Button::new("proofread-narrow-overflow")
            .small()
            .ghost()
            .flex_shrink_0()
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(name)
            .tooltip(name)
            .dropdown_menu(move |menu, _, _| {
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
                let ask = |ask: NarrowAsk| {
                    let detail = detail.clone();
                    let owner = owner.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        detail.update(cx, |_, cx| {
                            cx.emit(DetailAsk {
                                review: owner.clone(),
                                event: DetailEvent::Narrow(ask),
                            })
                        });
                    }
                };
                let mut menu = menu;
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
                if has_commits {
                    menu =
                        menu.item(PopupMenuItem::new("Commits").on_click(ask(NarrowAsk::Commits)));
                }
                menu = menu.item(
                    PopupMenuItem::new(plugin_runs.clone()).on_click(ask(NarrowAsk::PluginRuns)),
                );
                if let Some(filter) = &filter {
                    menu = menu.item(
                        PopupMenuItem::new(filter.clone()).on_click(ask(NarrowAsk::FileFilter)),
                    );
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
            })
            .into_any_element()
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
