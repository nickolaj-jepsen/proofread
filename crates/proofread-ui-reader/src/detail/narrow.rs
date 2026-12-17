//! The diff bar of a narrow window: the controls that stand in for the list
//! column and for what no longer fits in the bar.
//!
//! The workspace says what the bar holds ([`NarrowBar`], set while it renders,
//! the way it says whether the list is beside the diff); the region draws it and
//! asks for what it cannot open itself ([`NarrowAsk`]).

use gpui_kit::component::kbd::Kbd;

use super::*;

/// What a view the bar cannot open itself is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrowAsk {
    /// The Findings list, over the diff.
    Findings,
    /// The Threads list, over the diff.
    Threads,
    /// The review's description and commits, over the diff.
    Commits,
    /// The analyzers and the runs kept with the review, over the diff.
    PluginRuns,
    /// The chooser of the file filter.
    FileFilter,
}

/// What the workspace gives the bar of a window with no list column.
#[derive(Clone, Debug, Default)]
pub struct NarrowBar {
    /// How many findings the draft holds.
    pub findings: usize,
    /// Whether the review has a forge that keeps threads on it.
    pub has_threads: bool,
    /// How many threads the forge has on the review, once they are known.
    pub threads: Option<usize>,
    /// Whether the review has commits to list.
    pub has_commits: bool,
    /// The file filter's control as the list's header words it ("Show: all"),
    /// while a plugin offers filters or one is on.
    pub filter: Option<String>,
    /// The Plugin runs entry's name, with what the runs are doing.
    pub plugin_runs: String,
    /// The follow-a-file control the wide bar has: its name, and why it is
    /// unavailable when it is.
    pub follow: (String, Option<String>),
    /// The review's own facts, whole: the branches and revisions it is pinned
    /// to, which the header's second row may cut short.
    pub details: Vec<String>,
}

/// The name of the file at the end of a path.
fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl ReviewDetail {
    /// What the file picker button says: the file and where it is among the
    /// review's files ("drafts.rs · file 3/9"). The second is the same with the
    /// file's whole path, which is what its accessible name and its tooltip say.
    ///
    /// It counts no marks: marking files is a help, not a step every review
    /// has to finish.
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

    /// The controls the bar carries in place of the list column: the file
    /// picker, the Findings and Threads buttons and the overflow menu.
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

    /// The overflow menu: every control the narrow bar has no room for.
    fn render_overflow(&self, bar: &NarrowBar, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let detail = cx.entity();
        let owner = self.owner.clone();
        let single = self.choices.single_file;
        let split = self.choices.split;
        let split_name = self.split_name();
        let continuous_scroll = self.follows_scroll();
        let filter = bar.filter.clone();
        let plugin_runs = bar.plugin_runs.clone();
        let has_commits = bar.has_commits;
        let details = bar.details.clone();
        let (follow_name, follow_unavailable) = bar.follow.clone();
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
            "More: diff switches, commits, plugin runs, follow file, file filter, branch details"
        } else {
            "More: diff switches, plugin runs, follow file, file filter, review details"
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
                    .separator();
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
                menu = match &follow_unavailable {
                    None => menu.item(PopupMenuItem::new(follow_name.clone()).on_click({
                        let detail = detail.clone();
                        let owner = owner.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            detail.update(cx, |_, cx| {
                                cx.emit(DetailAsk {
                                    review: owner.clone(),
                                    event: DetailEvent::FollowFile,
                                })
                            });
                        }
                    })),
                    Some(reason) => menu.item(
                        PopupMenuItem::new(format!("{follow_name}: {reason}")).disabled(true),
                    ),
                };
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
                        // A fact is one line, cut at the menu's width with its
                        // whole text in a tooltip, never run past the edge.
                        let line = line.clone();
                        menu = menu.item(PopupMenuItem::element(move |_, _| {
                            let tip = line.clone();
                            div()
                                .id(format!("proofread-narrow-detail/{index}"))
                                .role(Role::MenuItem)
                                .test_support()
                                .aria_label(line.clone())
                                .max_w(rems(22.))
                                .truncate()
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                })
                                .child(line.clone())
                        }));
                    }
                }
                menu
            })
            .into_any_element()
    }
}
