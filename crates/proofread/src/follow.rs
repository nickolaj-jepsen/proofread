use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, Size, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, size,
};
use proofread_git::{
    ComparisonBase, FileHistoryChangeKind, FileHistoryEntry, FileHistoryPage, FileHistoryPath,
};
use proofread_review::ComparisonId;

use crate::Proofread;
use crate::identity;
use proofread_ui_reader::detail::DetailPosition;
use proofread_ui_repositories::history::{self, SelectHandler};

pub(crate) const PANE_TITLE: &str = "File history";

fn scope_label(path: &str) -> String {
    format!("Following {path}")
}

pub(crate) struct FollowOrigin {
    pub(crate) commit: ComparisonId,
    pub(crate) base: ComparisonBase,
    pub(crate) position: DetailPosition,
}

pub(crate) enum FollowState {
    Reading,
    Ready(FileHistoryPage),
    Failed(String),
}

pub(crate) struct FollowScope {
    path: FileHistoryPath,
    origin: FollowOrigin,
    state: FollowState,
    notice: Option<String>,
}

impl FollowScope {
    pub(crate) fn reading(path: FileHistoryPath, origin: FollowOrigin) -> Self {
        Self {
            path,
            origin,
            state: FollowState::Reading,
            notice: None,
        }
    }

    pub(crate) fn path(&self) -> &FileHistoryPath {
        &self.path
    }

    pub(crate) fn display(&self) -> &str {
        self.path.display()
    }

    pub(crate) fn origin(&self) -> &FollowOrigin {
        &self.origin
    }

    pub(crate) fn entries(&self) -> &[FileHistoryEntry] {
        match &self.state {
            FollowState::Ready(page) => page.entries(),
            _ => &[],
        }
    }

    pub(crate) fn entry(&self, commit: &ComparisonId) -> Option<&FileHistoryEntry> {
        self.entries()
            .iter()
            .find(|entry| &entry.comparison_id() == commit)
    }

    pub(crate) fn finish(&mut self, page: FileHistoryPage) {
        self.state = FollowState::Ready(page);
        self.notice = None;
    }

    pub(crate) fn restart(&mut self) {
        self.state = FollowState::Reading;
        self.notice = None;
    }

    pub(crate) fn fail(&mut self, problem: String) {
        self.state = FollowState::Failed(problem);
    }

    pub(crate) fn note(&mut self, notice: Option<String>) {
        self.notice = notice;
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn summary(&self) -> String {
        match &self.state {
            FollowState::Reading => "Reading this file's history…".to_owned(),
            FollowState::Failed(_) => "This file's history could not be read.".to_owned(),
            FollowState::Ready(page) if page.is_empty() => {
                format!("No commit in this history touched {}.", self.path.display())
            }
            FollowState::Ready(page) => {
                let count = page.entries().len();
                format!(
                    "{count} commit{} changed this file · newest first",
                    if count == 1 { "" } else { "s" }
                )
            }
        }
    }

    fn bound(&self) -> Option<String> {
        match &self.state {
            FollowState::Ready(page) if page.truncated() => Some(format!(
                "Newest {} commits shown. Older changes are not listed.",
                page.limit()
            )),
            _ => None,
        }
    }
}

pub(crate) fn body(
    scope: &FollowScope,
    scroll: &VirtualListScrollHandle,
    entity: Entity<Proofread>,
    window: &Window,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
    let count = scope.entries().len();
    let sizes: Rc<Vec<Size<Pixels>>> =
        Rc::new(vec![size(gpui_kit::Pixels::ZERO, row_height); count]);
    let summary = scope.summary();
    let bound = scope.bound();
    let notice = scope.notice().map(str::to_owned);
    let problem = match &scope.state {
        FollowState::Failed(problem) => Some(problem.clone()),
        _ => None,
    };
    let empty_hint =
        matches!(&scope.state, FollowState::Ready(page) if page.is_empty()).then(|| {
            format!(
                "{} may be newer than the commits this repository holds, an earlier \
                 name of it may not have been detected as a rename, or the commit \
                 this review came from may no longer be reachable from a ref.",
                scope.display()
            )
        });

    let list = (count > 0).then(|| {
        v_virtual_list(
            entity,
            "proofread-follow-list",
            sizes,
            move |this, range, window, cx| {
                let shown = this.selection().cloned();
                let Some(scope) = this.followed() else {
                    return Vec::new();
                };
                let entries = scope.entries();
                let followed = scope.display().to_owned();
                let on_select: SelectHandler =
                    Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                        this.select_follow_row(id.clone(), cx)
                    }));
                let mut built = Vec::with_capacity(range.len());
                for index in range {
                    let Some(entry) = entries.get(index) else {
                        continue;
                    };
                    built.push(row(
                        entry,
                        &followed,
                        shown.as_ref() == Some(&entry.comparison_id()),
                        on_select.clone(),
                        window,
                        cx,
                    ));
                }
                built
            },
        )
        .track_scroll(scroll)
    });

    div()
        .id("proofread-follow-body")
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .id("proofread-follow-band")
                .role(Role::Group)
                .test_support()
                .aria_label(scope_label(scope.display()))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .px(proofread_theme::INSET)
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.group_box)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .id("proofread-follow-path")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(scope.display().to_owned())
                                .min_w_0()
                                .truncate()
                                .text_size(proofread_theme::SMALL)
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(scope.display().to_owned()),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("proofread-return-to-review")
                                .small()
                                .outline()
                                .flex_shrink_0()
                                .label("Return to review")
                                .tooltip("Return to the comparison and position you left")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.return_to_review(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("proofread-follow-summary")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(summary.clone())
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(summary),
                )
                .when_some(bound, |this, bound| {
                    this.child(
                        div()
                            .id("proofread-follow-bound")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(bound.clone())
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(bound),
                    )
                })
                .when_some(notice, |this, notice| {
                    this.child(
                        div()
                            .id("proofread-follow-notice")
                            .role(Role::Alert)
                            .test_support()
                            .aria_label(notice.clone())
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.danger)
                            .child(notice),
                    )
                }),
        )
        .child(match list {
            Some(list) => div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(list)
                .into_any_element(),
            None => div()
                .id("proofread-follow-status")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap_2()
                .p_3()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .when_some(problem, |this, problem| {
                    this.child(
                        div()
                            .id("proofread-follow-problem")
                            .role(Role::Alert)
                            .test_support()
                            .aria_label(problem.clone())
                            .whitespace_normal()
                            .text_color(theme.danger)
                            .child(problem),
                    )
                    .child(
                        Button::new("proofread-follow-retry")
                            .small()
                            .outline()
                            .label("Read this file's history again")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.retry_follow(cx);
                            })),
                    )
                })
                .when_some(empty_hint, |this, hint| {
                    this.child(
                        div()
                            .id("proofread-follow-empty")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(hint.clone())
                            .whitespace_normal()
                            .child(hint),
                    )
                })
                .into_any_element(),
        })
        .into_any_element()
}

fn row(
    entry: &FileHistoryEntry,
    followed: &str,
    selected: bool,
    on_select: SelectHandler,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
    let transition = change_label(entry, followed);
    let id = entry.comparison_id();
    div()
        .id(identity::follow_row(entry.oid()))
        .role(Role::ListItem)
        .test_support()
        .aria_label(format!(
            "{} · {} · {transition}",
            entry.short_oid(),
            entry.subject()
        ))
        .aria_selected(selected)
        .flex_shrink_0()
        .h(row_height)
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .px(proofread_theme::INSET)
        .border_b_1()
        .border_color(theme.border)
        .when(selected, |this| {
            this.bg(theme.list_active).text_color(theme.foreground)
        })
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
                .text_color(theme.foreground)
        })
        .child(
            div()
                .id(identity::follow_subject(entry.oid()))
                .test_support()
                .aria_label(entry.subject().to_owned())
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .child(entry.subject().to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(format!("{} · {transition}", entry.short_oid())),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx)
        })
        .into_any_element()
}

fn change_label(entry: &FileHistoryEntry, followed: &str) -> String {
    let path = entry.path().display();
    let label = match entry.previous_path() {
        Some(previous) => format!("{} → {path}", previous.display()),
        None => {
            let kind = match entry.change() {
                FileHistoryChangeKind::Added => "added",
                FileHistoryChangeKind::Deleted => "deleted",
                FileHistoryChangeKind::Renamed => "renamed",
                FileHistoryChangeKind::ModeChanged => "mode changed",
                FileHistoryChangeKind::Modified => "modified",
                _ => "changed",
            };
            if path == followed {
                kind.to_owned()
            } else {
                format!("{kind} · {path}")
            }
        }
    };
    let extra = entry.changes().len().saturating_sub(1);
    if extra == 0 {
        label
    } else {
        format!("{label} (+{extra} more)")
    }
}
