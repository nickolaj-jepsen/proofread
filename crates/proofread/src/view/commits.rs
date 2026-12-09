//! A pull request's individual commits, within reach beside its description.
//!
//! The disclosure Ctrl-Shift-H opens shows the description and then the
//! commits, so intent can be understood without history becoming the primary
//! navigation. The rows have the design of a local branch review's commit
//! list: short id, subject and author, truncated to the width there is. What a
//! row does not show (the full id, the whole message, when it was authored) is
//! one button away, reachable with Tab, and the full id can be copied.
//!
//! Opening a single commit's own changes is not offered here: a pull request
//! is read as one comparison, and a commit's own diff would be a second review
//! surface. Every state is said in words: reading, unreadable (with a way to
//! try again), cut off by the provider's own bound, and not listed by this
//! provider at all.

use std::collections::BTreeSet;

use proofread_extensions::{CommitList, ForgeCommit, ForgeCommits};

use super::*;

/// What the commits section needs to be drawn.
pub(crate) struct CommitsView {
    /// What the host knows; `None` until the reviewer first opened the
    /// disclosure, which is also when reading starts.
    pub(crate) state: Option<ForgeCommits>,
    /// The provider's title, for the sentences that name it.
    pub(crate) provider: String,
    /// The commits whose details are open.
    pub(crate) expanded: BTreeSet<String>,
}

impl Proofread {
    /// The commits section's data, read from the host and the workspace.
    pub(super) fn commits_view(&self, cx: &App) -> CommitsView {
        CommitsView {
            state: self.extensions.read(cx).forge_commits(),
            provider: self.opened_provider_title(cx),
            expanded: self.review.commits_expanded.clone(),
        }
    }

    /// Open or close one commit's details.
    pub(crate) fn toggle_commit_details(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.review.commits_expanded.remove(id) {
            self.review.commits_expanded.insert(id.to_owned());
        }
        cx.notify();
    }

    /// Read the commits again after they could not be read.
    pub(crate) fn retry_commits(&mut self, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.refresh_forge_commits(cx));
        cx.notify();
    }
}

/// The section under the description: the pull request's commits, or the
/// state that stands in for them.
pub(crate) fn render_commits(view: &CommitsView, cx: &mut Context<Proofread>) -> AnyElement {
    let theme = cx.theme();
    let status = |id: &'static str, text: String| {
        div()
            .id(id)
            .role(Role::Status)
            .test_support()
            .aria_label(text.clone())
            .py_1()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .whitespace_normal()
            .child(text)
    };
    let body = match &view.state {
        None | Some(ForgeCommits::Loading) => status(
            "proofread-commits-loading",
            format!("Reading the commits from {}…", view.provider),
        )
        .into_any_element(),
        Some(ForgeCommits::Unsupported) => status(
            "proofread-commits-unsupported",
            format!(
                "{} does not list a pull request's commits, so none are shown here. The \
                 description, files and threads are unaffected.",
                view.provider
            ),
        )
        .into_any_element(),
        Some(ForgeCommits::Failed(failure)) => {
            let text = format!(
                "The commits could not be listed. {} Nothing else is affected.",
                failure.message()
            );
            div()
                .id("proofread-commits-failed")
                .role(Role::Alert)
                .test_support()
                .aria_label(text.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.danger)
                .child(div().min_w_0().whitespace_normal().child(text))
                .child(
                    Button::new("proofread-commits-retry")
                        .xsmall()
                        .outline()
                        .label("Try again")
                        .accessibility_label("Try listing the commits again")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.retry_commits(cx)),
                        ),
                )
                .into_any_element()
        }
        Some(ForgeCommits::Loaded(list)) => list_of(list, view, cx),
    };
    div()
        .id("proofread-pr-commits")
        .role(Role::Group)
        .test_support()
        .aria_label("Commits of the pull request")
        .flex()
        .flex_col()
        .child(body)
        .into_any_element()
}

fn list_of(list: &CommitList, view: &CommitsView, cx: &mut Context<Proofread>) -> AnyElement {
    let commit_rows: Vec<AnyElement> = list
        .commits()
        .iter()
        .map(|commit| commit_row(commit, view.expanded.contains(commit.id()), cx))
        .collect();
    let theme = cx.theme();
    let mut rows = div().flex().flex_col();
    if list.commits().is_empty() {
        rows = rows.child(
            div()
                .id("proofread-pr-commits-empty")
                .role(Role::Status)
                .test_support()
                .aria_label("This pull request lists no commits.")
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child("This pull request lists no commits."),
        );
    }
    for row in commit_rows {
        rows = rows.child(row);
    }
    let shown = list.commits().len();
    let cut = match (list.truncated(), list.total()) {
        (false, _) => None,
        (true, Some(total)) if total as usize > shown => Some(format!(
            "Showing the first {shown} of {total} commits ({} stopped there).",
            view.provider
        )),
        (true, _) => Some(format!(
            "Showing the first {shown} of at least {} commits ({} stopped there).",
            shown + 1,
            view.provider
        )),
    };
    let heading = format!(
        "{} commit{}, oldest first",
        shown,
        if shown == 1 { "" } else { "s" }
    );
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .id("proofread-pr-commits-heading")
                .role(Role::Label)
                .test_support()
                .aria_label(heading.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(heading),
        )
        .child(
            div()
                .id("proofread-pr-commit-list")
                .role(Role::List)
                .test_support()
                .aria_label("Commits of the pull request")
                .child(rows),
        )
        .when_some(cut, |this, text| {
            this.child(
                div()
                    .id("proofread-pr-commits-truncated")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .py_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .whitespace_normal()
                    .child(text),
            )
        })
        .into_any_element()
}

fn commit_row(commit: &ForgeCommit, open: bool, cx: &mut Context<Proofread>) -> AnyElement {
    let theme = cx.theme();
    let id = commit.id().to_owned();
    let label = format!(
        "{} · {} · {}",
        commit.short_id(),
        commit.subject(),
        commit.author()
    );
    let toggle_id = id.clone();
    let copy_id = id.clone();
    let header = div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .id(format!("proofread-pr-commit/{id}"))
                .role(Role::ListItem)
                .test_support()
                .aria_label(label.clone())
                .flex_1()
                .min_w_0()
                .py_1()
                .px_1()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.foreground)
                .child(label),
        )
        .child(
            Button::new(format!("proofread-pr-commit-toggle/{id}"))
                .xsmall()
                .ghost()
                .flex_shrink_0()
                .label(if open { "Hide" } else { "Details" })
                .selected(open)
                .aria_expanded(open)
                .accessibility_label(format!("Details of commit {}", commit.short_id()))
                .tooltip("The full id, the whole message and when it was authored")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_commit_details(&toggle_id, cx);
                })),
        );
    let details = open.then(|| {
        let full = format!("Commit {}", commit.id());
        let by = format!("Authored {} by {}", commit.authored_at(), commit.author());
        div()
            .id(format!("proofread-pr-commit-details/{id}"))
            .role(Role::Group)
            .test_support()
            .aria_label(format!("Details of commit {}", commit.short_id()))
            .flex()
            .flex_col()
            .gap_1()
            .px_1()
            .pb_1()
            .text_size(proofread_theme::SMALL)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(format!("proofread-pr-commit-id/{id}"))
                            .role(Role::Label)
                            .test_support()
                            .aria_label(full.clone())
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .text_color(theme.foreground)
                            .child(full),
                    )
                    .child(
                        Button::new(format!("proofread-pr-commit-copy/{id}"))
                            .xsmall()
                            .ghost()
                            .flex_shrink_0()
                            .label("Copy id")
                            .accessibility_label(format!(
                                "Copy the full id of commit {}",
                                commit.short_id()
                            ))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    copy_id.clone(),
                                ));
                            })),
                    ),
            )
            .child(
                div()
                    .id(format!("proofread-pr-commit-time/{id}"))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(by.clone())
                    .text_color(theme.muted_foreground)
                    .child(by),
            )
            .child(
                // The scroll owner wraps its element, so the message is named
                // by the element around it.
                div()
                    .id(format!("proofread-pr-commit-message/{id}"))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(commit.message().to_owned())
                    .text_color(theme.foreground)
                    .child(
                        div()
                            .max_h(rems(6.))
                            .overflow_y_scrollbar()
                            .whitespace_normal()
                            .child(commit.message().to_owned()),
                    ),
            )
            .when_some(commit.url().map(str::to_owned), |this, url| {
                this.child(
                    div()
                        .id(format!("proofread-pr-commit-link/{id}"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(url.clone())
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(url),
                )
            })
    });
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .child(header)
        .children(details)
        .into_any_element()
}
