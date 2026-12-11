//! The branch review band: a target and a feature, pinned, and how they are
//! compared.
//!
//! A branch review is one comparison of the shared reader, not a layout of its
//! own: the detail region below this band draws the same diff, file stepping,
//! and tools it draws for a commit. The band only names what is being compared
//! — both resolved revisions, the merge base, and the mode — and offers the two
//! choices a reviewer has about it. It reads a [`BranchComparison`], which no
//! Git type appears in, so another source can supply the same band.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    popover::Popover,
};
use gpui_kit::{AnyElement, base::Selectable as _};
use gpui_kit::{
    ClickEvent, Context, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div,
    prelude::FluentBuilder as _,
};
use proofread_comparison::BranchComparison;
use proofread_comparison::BranchComparisonMode;
use proofread_comparison::PinnedRevision;
use proofread_git::BranchRequest;
use proofread_workspace_store::SavedSince;

use crate::review_name::{self, ReviewKind};
use crate::view::Proofread;

/// What the review of `request` is of, as its name goes.
fn review_kind(request: &BranchRequest) -> ReviewKind<'_> {
    ReviewKind::of(
        request.base().name(),
        request.head().name(),
        request.on(),
        request.shape(),
    )
}

/// What the workspace knows about the branch comparison it was asked for.
pub(crate) enum BranchState {
    /// The comparison is being read and prepared.
    Preparing,
    /// The comparison is on screen.
    Ready(Box<BranchComparison>),
    /// The comparison could not be read; the detail region says why.
    Failed,
}

/// The branch comparison the workspace is showing: the request it pinned and
/// where that request stands.
pub(crate) struct BranchReview {
    request: BranchRequest,
    /// What is new since the reviewer last read the branch, when the review
    /// offers it, and whether only that is shown.
    since: Option<SavedSince>,
    /// The review's own comparison, once read: what the handoff, the facts and
    /// an update compare against while the scope shows less.
    own: Option<Box<BranchComparison>>,
    state: BranchState,
}

impl BranchReview {
    /// A review whose comparison has been requested and not yet answered.
    pub(crate) fn preparing(request: BranchRequest, since: Option<SavedSince>) -> Self {
        Self {
            request,
            since,
            own: None,
            state: BranchState::Preparing,
        }
    }

    /// Whether only what is new is shown.
    pub(crate) fn scoped(&self) -> bool {
        self.since.as_ref().is_some_and(|since| since.shown)
    }

    /// The review's own comparison, read with the scope on: kept beside the
    /// narrower one on screen.
    pub(crate) fn keep_own(&mut self, own: BranchComparison) {
        self.own = Some(Box::new(own));
    }

    /// The review's own comparison, whatever scope is shown, once read.
    pub(crate) fn own_comparison(&self) -> Option<&BranchComparison> {
        if self.scoped() {
            self.own.as_deref()
        } else {
            self.ready_comparison()
        }
    }

    /// The comparison to read next: with the scope on, the review's own comes
    /// first, then the narrower one that is shown.
    pub(crate) fn next_read(&self) -> BranchRequest {
        if self.scoped() && self.own.is_none() {
            self.request.clone()
        } else {
            self.shown_request()
        }
    }

    /// Whether `request` answers the review's own read that comes before the
    /// scope's.
    pub(crate) fn awaits_own(&self, request: &BranchRequest) -> bool {
        self.scoped() && self.own.is_none() && &self.request == request
    }

    /// The pinned request: both revisions and the mode. It is the review's
    /// identity and what is saved, whatever scope is shown.
    pub(crate) fn request(&self) -> &BranchRequest {
        &self.request
    }

    /// Whether both sides are pinned by their full ids, so the review can never
    /// move: a commit, or a range of them.
    pub(crate) fn pinned_by_id(&self) -> bool {
        let by_id = |side: &PinnedRevision| side.name() == side.id();
        by_id(self.request.base()) && by_id(self.request.head())
    }

    /// What is new since the last read, when the review offers it.
    pub(crate) fn since(&self) -> Option<&SavedSince> {
        self.since.as_ref()
    }

    /// The comparison that is read and shown: the review's own, or, with the
    /// scope on, the head that was last read to the review's head. A branch
    /// that was rewritten has no "on top of", so the two are compared tip to
    /// tip.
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

    /// Whether the comparison is on screen or on its way, so asking for it
    /// again would change nothing.
    pub(crate) fn is_current(&self) -> bool {
        !matches!(self.state, BranchState::Failed)
    }

    pub(crate) fn ready(&mut self, review: BranchComparison) {
        self.state = BranchState::Ready(Box::new(review));
    }

    /// The comparison on screen, once it has been read.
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

/// The scope control: the whole review, or only what is new since the
/// reviewer last read the branch. Shown only when the review offers it.
fn scope_choices(since: &SavedSince, cx: &mut Context<Proofread>) -> AnyElement {
    let new_label = if since.rewritten {
        "New since your last read (branch was rewritten)".to_owned()
    } else if since.commits == 1 {
        "New since your last read (1 commit)".to_owned()
    } else {
        format!("New since your last read ({} commits)", since.commits)
    };
    let new_tooltip = if since.rewritten {
        "The branch was rewritten since your last read: its old head and its tip, as they stand"
    } else {
        "Only the commits added since the head you last read"
    };
    ButtonGroup::new("proofread-review-scope")
        .compact()
        .outline()
        .child(
            Button::new("proofread-review-scope/all")
                .xsmall()
                .label("All changes")
                .selected(!since.shown)
                .tooltip("The whole review")
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.set_review_scope(false, cx)),
                ),
        )
        .child(
            Button::new("proofread-review-scope/new")
                .xsmall()
                .label(new_label)
                .selected(since.shown)
                .tooltip(new_tooltip)
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.set_review_scope(true, cx)),
                ),
        )
        .into_any_element()
}

/// One labelled fact of the band, readable as a single accessible line.
///
/// `full` is the longer form hovering reveals: a revision shown by its short id
/// has its whole id there.
fn fact(
    id: &'static str,
    text: String,
    full: Option<String>,
    cx: &Context<Proofread>,
) -> AnyElement {
    div()
        .id(id)
        .when_some(full, |this, full| {
            this.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            })
        })
        .role(Role::Label)
        .test_support()
        .flex_shrink_0()
        .aria_label(text.clone())
        .text_size(proofread_theme::SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// The commits the feature added, as a bounded list of their own.
///
/// Each row is a commit a reviewer can open on its own: that leaves the
/// aggregate review, which is the honest meaning of reading one commit.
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
    // The scroll owner wraps its element, so the observed list is the wrapper.
    div()
        .id("proofread-branch-commits")
        .role(Role::List)
        .test_support()
        .aria_label("Commits of the feature")
        .child(rows)
        .into_any_element()
}

/// What the review header says of a branch review: its title, and the two
/// branches with the revisions the review is pinned to. The feature's revision
/// is the pinned head.
pub(crate) fn header_identity(
    review: &BranchReview,
    cx: &mut Context<Proofread>,
) -> (String, Vec<AnyElement>) {
    let request = review.request();
    let kind = review_kind(request);
    let facts = review
        .own_comparison()
        .map(|ready| review_name::facts_of(ready.commits(), ready.commits_truncated()))
        .unwrap_or_default();
    let title = review_name::title(&kind, &facts);
    // The line that says more than the title: what the commits are.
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
    // A review that follows a branch says where each side stands now, in plain
    // words: the branch names are in the title, the whole ids in Comparison….
    // A review pinned by id says it once, in the line above.
    if !review.pinned_by_id() {
        let muted = cx.theme().muted_foreground;
        let side = |id: &'static str, words: String, shown: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .flex_shrink_0()
                .aria_label(words)
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(shown)
                .into_any_element()
        };
        facts.extend([
            side(
                "proofread-branch-feature",
                format!(
                    "Feature {} · {}",
                    review_name::shown(request.head().name()),
                    request.head().short_id()
                ),
                format!("Head {}", request.head().short_id()),
            ),
            side(
                "proofread-branch-target",
                format!(
                    "Target {} · {}",
                    review_name::shown(request.base().name()),
                    request.base().short_id()
                ),
                format!("Target {}", request.base().short_id()),
            ),
        ]);
    }
    (title, facts)
}

/// The facts the review header's second row may cut short, whole: both
/// branches with their full revisions.
pub(crate) fn header_details(review: &BranchReview) -> Vec<String> {
    let request = review.request();
    vec![
        format!("Target {}: {}", request.base().name(), request.base().id()),
        format!("Feature {}: {}", request.head().name(), request.head().id()),
    ]
}

/// The band above a branch comparison.
///
/// It names what is on screen: the scope, when there is one, the two sides of
/// the comparison and how many files it changes. The merge base, the full ids
/// and the choices about the comparison are in [`comparison_menu`], so the band
/// says nothing the header does.
pub(crate) fn render_branch_band(review: &BranchReview, cx: &mut Context<Proofread>) -> AnyElement {
    let request = review.request();
    let scope = review.since().map(|since| scope_choices(since, cx));
    let theme = cx.theme();
    let mode = request.mode();
    let kind = review_kind(request);
    let title = review_name::title(
        &kind,
        &review
            .ready_comparison()
            .map(|ready| review_name::facts_of(ready.commits(), ready.commits_truncated()))
            .unwrap_or_default(),
    );
    let target_line = match &review.state {
        BranchState::Ready(ready) => format!(
            "{} → {}",
            ready.comparison().original().label(),
            ready.comparison().modified().label()
        ),
        BranchState::Preparing => format!("{} comparison…", mode.label()),
        BranchState::Failed => format!("{} comparison · not available", mode.label()),
    };
    let files = match &review.state {
        BranchState::Ready(ready) => Some(match ready.comparison().files().len() {
            1 => "1 changed file".to_owned(),
            count => format!("{count} changed files"),
        }),
        _ => None,
    };
    // The full ids behind the short ones of the comparison's own line, of the
    // comparison that is shown.
    let target_ids = match (&review.state, review.shown_request()) {
        (BranchState::Ready(ready), shown) => Some(format!(
            "From {} to {}",
            match shown.mode() {
                BranchComparisonMode::MergeBase =>
                    format!("the merge base {}", ready.merge_base().unwrap_or("none")),
                BranchComparisonMode::TipToTip => format!("the tip {}", shown.base().id()),
            },
            shown.head().id()
        )),
        _ => None,
    };
    div()
        .id("proofread-branch-review")
        .role(Role::Group)
        .test_support()
        .aria_label(format!("Branch review: {title}"))
        .flex_shrink_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .children(scope)
        .child(
            div()
                .id("proofread-comparison-target")
                .role(Role::Label)
                .test_support()
                .flex_shrink(1.)
                .min_w_0()
                .aria_label(target_line.clone())
                .when_some(target_ids, |this, ids| {
                    this.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(ids.clone()).build(window, cx)
                    })
                })
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(target_line),
        )
        .when_some(files, |this, text| {
            this.child(fact("proofread-branch-files", text, None, cx))
        })
        .into_any_element()
}

/// The header's **Comparison…**: what the review is made of, which is more than
/// its line says. It opens the merge base, the full ids to copy, the choice of
/// base and the check for new revisions. It describes the review's own
/// comparison, whatever scope is on screen. A review pinned by id can never
/// move, so it offers neither the base choice nor the check.
pub(crate) fn comparison_menu(
    review: &BranchReview,
    unsupported_by: Option<String>,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let request = review.request().clone();
    let this = cx.entity();
    let merge_base = review.own_comparison().map(|own| match own.merge_base() {
        Some(id) => id.to_owned(),
        None => String::new(),
    });
    let pinned = review.pinned_by_id();
    let mode = request.mode();
    let theme = cx.theme();
    let (muted, foreground) = (theme.muted_foreground, theme.foreground);
    Popover::new("proofread-branch-comparison-popover")
        .anchor(gpui_kit::Anchor::TopRight)
        .trigger(
            Button::new("proofread-branch-comparison")
                .xsmall()
                .ghost()
                .label("Comparison…")
                .accessibility_label("Comparison: merge base, ids and base")
                .tooltip("The merge base, the whole ids, and what the review is compared from"),
        )
        .content(move |_, _, _| {
            let merge_base_line = match merge_base.as_deref() {
                Some("") => "No merge base: the histories share no commit".to_owned(),
                Some(id) => format!("Merge base {id}"),
                None => "Merge base: still being read".to_owned(),
            };
            let ids = format!(
                "Target {}: {}\nFeature {}: {}\nMerge base: {}",
                request.base().name(),
                request.base().id(),
                request.head().name(),
                request.head().id(),
                merge_base
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .unwrap_or("none"),
            );
            let on_mode = |mode: BranchComparisonMode, this: &Entity<Proofread>| {
                let this = this.clone();
                move |_: &ClickEvent, _: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
                    this.update(cx, |this, cx| this.set_branch_mode(mode, cx));
                }
            };
            let check = {
                let this = this.clone();
                let button = Button::new("proofread-revision-check")
                    .xsmall()
                    .ghost()
                    .icon(IconName::RefreshCw);
                match &unsupported_by {
                    Some(title) => button
                        .disabled(true)
                        .accessibility_label(format!(
                            "Check for new revisions, not supported by {title}"
                        ))
                        .tooltip(format!(
                            "{title} cannot say whether this pull request moved, so Proofread \
                             cannot check for a newer revision."
                        )),
                    None => button
                        .accessibility_label("Check for new revisions")
                        .tooltip(
                            "Look for a newer revision of this review. Nothing on screen changes.",
                        )
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.check_for_revisions(true, cx));
                        }),
                }
            };
            let copy = {
                let ids = ids.clone();
                Button::new("proofread-branch-copy-ids")
                    .xsmall()
                    .ghost()
                    .label("Copy ids")
                    .accessibility_label("Copy the full revision ids")
                    .tooltip("Copy the full target, feature and merge base ids")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(ids.clone()));
                    })
            };
            div()
                .id("proofread-branch-comparison-details")
                .role(Role::Group)
                .test_support()
                .aria_label("Comparison")
                .flex()
                .flex_col()
                .gap_2()
                .min_w(gpui_kit::rems(16.))
                .child(
                    div()
                        .id("proofread-branch-merge-base")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(match merge_base.as_deref() {
                            Some(id) if !id.is_empty() => {
                                format!("Merge base {}", id.chars().take(7).collect::<String>())
                            }
                            _ => merge_base_line.clone(),
                        })
                        .text_size(proofread_theme::SMALL)
                        .text_color(foreground)
                        .child(merge_base_line),
                )
                .when(!pinned, |this_| {
                    this_.child(
                        div()
                            .id("proofread-branch-modes")
                            .role(Role::Group)
                            .test_support()
                            .aria_label("Branch comparison mode")
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(proofread_theme::SMALL)
                            .text_color(muted)
                            .child("Changes from")
                            .child(
                                ButtonGroup::new("proofread-branch-mode-choices")
                                    .compact()
                                    .outline()
                                    .child(
                                        Button::new("proofread-branch-mode/merge-base")
                                            .xsmall()
                                            .label(BranchComparisonMode::MergeBase.label())
                                            .selected(mode == BranchComparisonMode::MergeBase)
                                            .accessibility_label("Compare from the merge base")
                                            .tooltip(
                                                "What the feature proposes since it left the target",
                                            )
                                            .on_click(on_mode(
                                                BranchComparisonMode::MergeBase,
                                                &this,
                                            )),
                                    )
                                    .child(
                                        Button::new("proofread-branch-mode/tip-to-tip")
                                            .xsmall()
                                            .label(BranchComparisonMode::TipToTip.label())
                                            .selected(mode == BranchComparisonMode::TipToTip)
                                            .accessibility_label("Compare tip to tip")
                                            .tooltip("The two tips exactly as they stand")
                                            .on_click(on_mode(
                                                BranchComparisonMode::TipToTip,
                                                &this,
                                            )),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(copy)
                        .when(!pinned, |row| row.child(check)),
                )
        })
        .into_any_element()
}
