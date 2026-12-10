//! The Follow this file scope: one file's history across a repository's commits.
//!
//! A comparison answers one question: what did this commit do to this file.
//! Following the file asks the question that spans commits — when else was it
//! changed, under which name, and where is it now — so the answer belongs in
//! the history pane, the region that already answers "which commit do I read
//! next". The scope replaces that region's contents with the commits that
//! touched the followed file, states the file and the size of the answer in one
//! band above them, and offers the one command that leaves the scope.
//!
//! The rows are navigation, not a report. Selecting one selects that commit's
//! comparison and lands on the followed file inside it, so the reviewer reads
//! the change at each commit without finding the file again; returning restores
//! the comparison and the file and change the reviewer left. Nothing here
//! checks anything out, and no row stands for a file the adapter did not
//! actually track: an empty answer is stated, not filled with a similar name.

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

/// The history pane's title while a file's history is in scope.
///
/// The region keeps its job — choose the commit to read — and names its new
/// scope, so a narrowed list is never mistaken for the whole repository.
pub(crate) const PANE_TITLE: &str = "File history";

/// The band's accessible name for the whole scope.
fn scope_label(path: &str) -> String {
    format!("Following {path}")
}

/// The comparison and review position the reviewer left to follow the file.
///
/// It is what "return to review" restores: the commit, the baseline it was
/// compared with (a chosen parent is a different comparison), and the file and
/// change the reviewer was reading.
pub(crate) struct FollowOrigin {
    pub(crate) commit: ComparisonId,
    pub(crate) base: ComparisonBase,
    pub(crate) position: DetailPosition,
}

/// What the scope currently knows about the file's history.
pub(crate) enum FollowState {
    /// The query is reading on the background executor.
    Reading,
    /// The answer, bounded and newest first.
    Ready(FileHistoryPage),
    /// Why the answer could not be read.
    Failed(String),
}

/// One file the reviewer is following, with the answer so far.
pub(crate) struct FollowScope {
    /// The file as Git names it. Equality is over its raw bytes, so two paths
    /// that only differ in presentation are still two files.
    path: FileHistoryPath,
    origin: FollowOrigin,
    state: FollowState,
    /// A fact about the followed file that belongs to the scope rather than to
    /// one row.
    notice: Option<String>,
}

impl FollowScope {
    /// A scope that has asked for the file's history and not answered yet.
    pub(crate) fn reading(path: FileHistoryPath, origin: FollowOrigin) -> Self {
        Self {
            path,
            origin,
            state: FollowState::Reading,
            notice: None,
        }
    }

    /// The file being followed.
    pub(crate) fn path(&self) -> &FileHistoryPath {
        &self.path
    }

    /// The file's display path — the same string the comparison prints.
    pub(crate) fn display(&self) -> &str {
        self.path.display()
    }

    /// The comparison and position the reviewer left.
    pub(crate) fn origin(&self) -> &FollowOrigin {
        &self.origin
    }

    /// The commits read so far, newest first; empty while reading or on error.
    pub(crate) fn entries(&self) -> &[FileHistoryEntry] {
        match &self.state {
            FollowState::Ready(page) => page.entries(),
            _ => &[],
        }
    }

    /// The row for one comparison, when this file's history contains it.
    pub(crate) fn entry(&self, commit: &ComparisonId) -> Option<&FileHistoryEntry> {
        self.entries()
            .iter()
            .find(|entry| &entry.comparison_id() == commit)
    }

    /// Adopt the answer: the bounded page of commits that touched the file.
    pub(crate) fn finish(&mut self, page: FileHistoryPage) {
        self.state = FollowState::Ready(page);
        self.notice = None;
    }

    /// Ask the same question again, keeping the file and the origin.
    pub(crate) fn restart(&mut self) {
        self.state = FollowState::Reading;
        self.notice = None;
    }

    /// Record that the history could not be read, keeping the reason.
    pub(crate) fn fail(&mut self, problem: String) {
        self.state = FollowState::Failed(problem);
    }

    /// State one fact about the followed file for as long as it holds.
    pub(crate) fn note(&mut self, notice: Option<String>) {
        self.notice = notice;
    }

    /// The fact the scope is stating instead of one row's story, if any.
    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// What the band says about the answer, in the file's own terms.
    fn summary(&self) -> String {
        match &self.state {
            FollowState::Reading => "Reading this file's history…".to_owned(),
            // The reason itself belongs to the region below, beside the control
            // that reads it again; the band states the outcome once.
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

    /// The explicit bound: how many commits are shown, and that more exist.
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

/// The scope band, then the rows it names.
///
/// The band is the scope's own statement: which file, how much of its history
/// this answer covers, and the one command that leaves. The rows below are the
/// commits themselves, each selected by its commit identity.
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
    // An empty answer has three honest explanations, and the band above names
    // the outcome. The difference matters to the reviewer: a file newer than the
    // history held here is expected, an undetected rename means the older
    // commits are listed under another name, and a review whose commit is no
    // longer reachable is stale rather than missing.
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
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.muted)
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
                        // The command belongs beside the object it leaves, and
                        // its label names both the destination and the act.
                        .child(
                            Button::new("proofread-return-to-review")
                                .xsmall()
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
            // Nothing to list: the reason is stated here once, with the action
            // that can change it, instead of an empty scrolling region.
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

/// One commit that touched the followed file.
///
/// The first line is the commit's subject. The second names the commit and what
/// it did to the file, and a rename states both of its names: `old → new`. A
/// reviewer stepping through the scope must be able to see that the file was
/// called something else at that commit, so the transition is never a bare
/// "renamed".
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
    // A path the adapter escaped for display round-trips exactly, but a byte
    // path is not text: the row's accessible name carries the same string the
    // comparison prints instead of the raw bytes.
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
        .px_3()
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

/// What one commit did to the followed file, in the review's own words.
///
/// A rename reads as the transition it is: the name the file had, then the name
/// it has at that commit. Rows older than a rename name the file under the name
/// it had there, because that is the name the reviewer is looking at in that
/// commit's comparison; a name the followed one never had is never invented. A
/// commit that touched the file along more than one name says how many
/// transitions it made rather than hiding them.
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
                // The adapter may describe a transition this band does not know
                // by name yet; it is still a change, and the file is still this
                // one.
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
