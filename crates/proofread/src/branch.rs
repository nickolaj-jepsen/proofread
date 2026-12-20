use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    clipboard::Clipboard,
};
use gpui_kit::{AnyElement, base::Selectable as _};
use gpui_kit::{
    ClickEvent, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div,
    prelude::FluentBuilder as _,
};
use proofread_comparison::BranchComparison;
use proofread_comparison::BranchComparisonMode;
use proofread_comparison::PinnedRevision;
use proofread_comparison::ReviewFacts;
use proofread_git::BranchRequest;
use proofread_workspace_store::SavedSince;

use crate::review_name::{self, ReviewKind};
use crate::view::Proofread;

fn review_kind(request: &BranchRequest) -> ReviewKind<'_> {
    ReviewKind::of(
        request.base().name(),
        request.head().name(),
        request.on(),
        request.shape(),
    )
}

pub(crate) enum BranchState {
    Preparing,
    Ready(Box<BranchComparison>),
    Failed,
}

pub(crate) struct BranchReview {
    request: BranchRequest,
    since: Option<SavedSince>,
    own: Option<Box<BranchComparison>>,
    state: BranchState,
}

impl BranchReview {
    pub(crate) fn preparing(request: BranchRequest, since: Option<SavedSince>) -> Self {
        Self {
            request,
            since,
            own: None,
            state: BranchState::Preparing,
        }
    }

    pub(crate) fn scoped(&self) -> bool {
        self.since.as_ref().is_some_and(|since| since.shown)
    }

    pub(crate) fn keep_own(&mut self, own: BranchComparison) {
        self.own = Some(Box::new(own));
    }

    pub(crate) fn own_comparison(&self) -> Option<&BranchComparison> {
        if self.scoped() {
            self.own.as_deref()
        } else {
            self.ready_comparison()
        }
    }

    pub(crate) fn next_read(&self) -> BranchRequest {
        if self.scoped() && self.own.is_none() {
            self.request.clone()
        } else {
            self.shown_request()
        }
    }

    pub(crate) fn awaits_own(&self, request: &BranchRequest) -> bool {
        self.scoped() && self.own.is_none() && &self.request == request
    }

    pub(crate) fn request(&self) -> &BranchRequest {
        &self.request
    }

    pub(crate) fn pinned_by_id(&self) -> bool {
        let by_id = |side: &PinnedRevision| side.name() == side.id();
        by_id(self.request.base()) && by_id(self.request.head())
    }

    pub(crate) fn of_uncommitted(&self) -> bool {
        proofread_git::is_uncommitted_name(self.request.head().name())
    }

    pub(crate) fn since(&self) -> Option<&SavedSince> {
        self.since.as_ref()
    }

    pub(crate) fn shown_request(&self) -> BranchRequest {
        match self.since.as_ref().filter(|since| since.shown) {
            Some(since) => BranchRequest::new(
                PinnedRevision::new(since.from.clone(), since.from.clone()),
                self.request.head().clone(),
                if since.rewritten {
                    BranchComparisonMode::TipToTip
                } else {
                    BranchComparisonMode::MergeBase
                },
            ),
            None => self.request.clone(),
        }
    }

    pub(crate) fn is_current(&self) -> bool {
        !matches!(self.state, BranchState::Failed)
    }

    pub(crate) fn ready(&mut self, review: BranchComparison) {
        self.state = BranchState::Ready(Box::new(review));
    }

    pub(crate) fn ready_comparison(&self) -> Option<&BranchComparison> {
        match &self.state {
            BranchState::Ready(ready) => Some(ready),
            _ => None,
        }
    }

    pub(crate) fn failed(&mut self) {
        self.state = BranchState::Failed;
    }
}

fn scope_choices(
    since: &SavedSince,
    of_uncommitted: bool,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let new_label = if of_uncommitted {
        "Changed since your last read".to_owned()
    } else if since.rewritten {
        "New since your last read (branch was rewritten)".to_owned()
    } else if since.commits == 1 {
        "New since your last read (1 commit)".to_owned()
    } else {
        format!("New since your last read ({} commits)", since.commits)
    };
    let new_tooltip = if of_uncommitted {
        "Only what differs from the files you last read"
    } else if since.rewritten {
        "The branch was rewritten since your last read: its old head and its tip, as they stand"
    } else {
        "Only the commits added since the head you last read"
    };
    ButtonGroup::new("proofread-review-scope")
        .compact()
        .outline()
        .child(
            Button::new("proofread-review-scope/all")
                .small()
                .label("All changes")
                .selected(!since.shown)
                .tooltip("The whole review")
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.set_review_scope(false, cx)),
                ),
        )
        .child(
            Button::new("proofread-review-scope/new")
                .small()
                .label(new_label)
                .selected(since.shown)
                .tooltip(new_tooltip)
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.set_review_scope(true, cx)),
                ),
        )
        .into_any_element()
}

pub(crate) fn commit_list(ready: &BranchComparison, cx: &mut Context<Proofread>) -> AnyElement {
    let theme = cx.theme();
    let mut rows = div().flex().flex_col();
    if ready.commits().is_empty() {
        rows = rows.child(
            div()
                .id("proofread-branch-commits-empty")
                .role(Role::Status)
                .test_support()
                .aria_label("The feature has no commits of its own.")
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child("The feature has no commits of its own."),
        );
    }
    for commit in ready.commits() {
        let id = commit.id().to_owned();
        let label = format!(
            "{} · {} · {}",
            commit.short_id(),
            commit.subject(),
            commit.author()
        );
        rows = rows.child(
            div()
                .id(format!("proofread-branch-commit/{id}"))
                .role(Role::ListItem)
                .test_support()
                .aria_label(label.clone())
                .flex_shrink_0()
                .py_1()
                .px_1()
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.foreground)
                .hover(|style| style.bg(theme.list_hover))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new("Open this commit on its own")
                        .build(window, cx)
                })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_branch_commit(&id, cx);
                })),
        );
    }
    if ready.commits_truncated() {
        rows = rows.child(
            div()
                .id("proofread-branch-commits-truncated")
                .role(Role::Status)
                .test_support()
                .aria_label("Older commits are not listed.")
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child("Older commits are not listed."),
        );
    }
    div()
        .id("proofread-branch-commits")
        .role(Role::List)
        .test_support()
        .aria_label("Commits of the feature")
        .child(rows)
        .into_any_element()
}

pub(crate) fn title(review: &BranchReview) -> String {
    let facts = facts_of(review);
    review_name::title(&review_kind(review.request()), &facts)
}

fn facts_of(review: &BranchReview) -> ReviewFacts {
    review
        .own_comparison()
        .map(|ready| review_name::facts_of(ready.commits(), ready.commits_truncated()))
        .unwrap_or_default()
}

pub(crate) fn header_facts(review: &BranchReview, cx: &mut Context<Proofread>) -> Vec<AnyElement> {
    let request = review.request();
    let kind = review_kind(request);
    let facts = facts_of(review);
    let line = review_name::detail(&kind, &facts, proofread_clock::Clock::now(cx));
    let muted_text = cx.theme().muted_foreground;
    let mut facts = Vec::new();
    if let Some(line) = line {
        facts.push(
            div()
                .id("proofread-review-detail")
                .role(Role::Label)
                .test_support()
                .min_w_0()
                .flex_shrink_1()
                .truncate()
                .aria_label(line.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(muted_text)
                .child(line)
                .into_any_element(),
        );
    }
    if review.of_uncommitted() {
        let on = format!("On {}", request.base().short_id());
        facts.push(
            div()
                .id("proofread-branch-target")
                .role(Role::Label)
                .test_support()
                .flex_shrink_0()
                .aria_label(format!(
                    "Compared with HEAD at {}",
                    request.base().short_id()
                ))
                .text_size(proofread_theme::SMALL)
                .text_color(muted_text)
                .child(on)
                .into_any_element(),
        );
    }
    facts
}

/// The review's two sides in words, the feature first.
fn revisions(request: &BranchRequest) -> [String; 2] {
    [("Feature", request.head()), ("Target", request.base())].map(|(side, revision)| {
        format!(
            "{side} {} · {}",
            review_name::shown(revision.name()),
            revision.short_id()
        )
    })
}

pub(crate) fn header_details(review: &BranchReview) -> Vec<String> {
    let request = review.request();
    if review.of_uncommitted() {
        return vec![format!("Compared with HEAD: {}", request.base().id())];
    }
    vec![
        format!("Target {}: {}", request.base().name(), request.base().id()),
        format!("Feature {}: {}", request.head().name(), request.head().id()),
    ]
}

pub(crate) fn render_branch_band(review: &BranchReview, cx: &mut Context<Proofread>) -> AnyElement {
    let Some(since) = review.since() else {
        return div().into_any_element();
    };
    div()
        .id("proofread-branch-scope")
        .test_support()
        .flex_shrink_0()
        .flex()
        .items_center()
        .px(proofread_theme::INSET)
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(scope_choices(since, review.of_uncommitted(), cx))
        .into_any_element()
}

fn shown_sides(review: &BranchReview) -> (String, Option<String>) {
    let mode = review.request().mode();
    let BranchState::Ready(ready) = &review.state else {
        let state = match &review.state {
            BranchState::Preparing => "is being read",
            _ => "is not available",
        };
        return (
            format!("The {} comparison {state}", mode.label().to_lowercase()),
            None,
        );
    };
    let shown = review.shown_request();
    let from = match shown.mode() {
        BranchComparisonMode::MergeBase => {
            format!("the merge base {}", ready.merge_base().unwrap_or("none"))
        }
        BranchComparisonMode::TipToTip => format!("the tip {}", shown.base().id()),
    };
    (
        format!(
            "{} → {}",
            ready.comparison().original().label(),
            ready.comparison().modified().label()
        ),
        Some(format!("From {from} to {}", shown.head().id())),
    )
}

/// The pinned sides in words, the way the review's row names them.
pub(crate) fn pinned_sides(review: &BranchReview) -> String {
    revisions(review.request()).join(", ")
}

/// What the branch is compared with, in full, above its commits.
pub(crate) fn comparison_facts(
    review: &BranchReview,
    unsupported_by: Option<String>,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let request = review.request();
    let merge_base = review
        .own_comparison()
        .map(|own| own.merge_base().map(str::to_owned));
    let (merge_base_line, merge_base_full) = match &merge_base {
        Some(Some(id)) => (
            format!("Merge base {}", id.chars().take(7).collect::<String>()),
            Some(format!("Merge base {id}")),
        ),
        Some(None) => (
            "No merge base: the histories share no commit".to_owned(),
            None,
        ),
        None => ("Merge base: still being read".to_owned(), None),
    };
    let (sides, sides_in_full) = shown_sides(review);
    let pinned = review.pinned_by_id();
    let ids = format!(
        "Target {}: {}\nFeature {}: {}\nMerge base: {}",
        request.base().name(),
        request.base().id(),
        request.head().name(),
        request.head().id(),
        merge_base.flatten().as_deref().unwrap_or("none"),
    );
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let line = |id: &'static str, words: String, full: Option<String>| {
        div()
            .id(id)
            .role(Role::Label)
            .test_support()
            .aria_label(words.clone())
            .min_w_0()
            .whitespace_normal()
            .when_some(full, |this, full| {
                this.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                })
            })
            .child(words)
    };
    let check = (!pinned).then(|| {
        let button = Button::new("proofread-revision-check")
            .small()
            .ghost()
            .icon(IconName::RefreshCw)
            .label("Refresh");
        match &unsupported_by {
            Some(title) => button
                .disabled(true)
                .accessibility_label(format!("Check for new revisions, not supported by {title}"))
                .tooltip(format!(
                    "{title} cannot say whether this pull request moved, so Proofread cannot \
                     check for a newer revision."
                )),
            None => button
                .accessibility_label("Check for new revisions")
                .tooltip("Look for a newer revision of this review. Nothing on screen changes.")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.check_for_revisions(true, cx);
                })),
        }
    });
    let [feature, target] = revisions(request);
    div()
        .id("proofread-branch-comparison-details")
        .role(Role::Group)
        .test_support()
        .aria_label("Comparison")
        .flex()
        .flex_col()
        .gap_1()
        .px(proofread_theme::INSET)
        .py_2()
        .border_b_1()
        .border_color(border)
        .text_size(proofread_theme::SMALL)
        .text_color(muted)
        .when(!pinned, |this| {
            this.child(line("proofread-branch-feature", feature, None))
                .child(line("proofread-branch-target", target, None))
        })
        .child(line("proofread-comparison-target", sides, sides_in_full))
        .child(line(
            "proofread-branch-merge-base",
            merge_base_line,
            merge_base_full,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Clipboard::new("proofread-branch-copy-ids")
                        .small()
                        .label("Copy ids")
                        .accessibility_label("Copy the full revision ids")
                        .tooltip("Copy the full target, feature and merge base ids")
                        .value(ids),
                )
                .children(check),
        )
        .into_any_element()
}
