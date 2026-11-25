//! The production Proofread window view.
//!
//! The window is a compact review workspace: a chrome band naming the current
//! context, a subordinate history pane, and a detail pane that receives the
//! surplus width. Opening the built-in sample review fills both panes, and an
//! approved plugin draws in one bounded band below that comparison. Nothing
//! here creates a repository or forge command that cannot work yet.

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    resizable::{ResizableState, h_resizable, resizable_panel},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, Role, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use proofread_extensions::{ComparisonToolSelection, ExtensionHost, ExtensionSources, PluginSlot};
use proofread_review::{ComparisonId, SourceProvenance};
use proofread_sample::{SampleCommit, SampleReview};

use crate::detail::ReviewDetail;
use crate::history;
use crate::{
    APP_NAME, DETAIL_COMPARISON_MIN_HEIGHT, DETAIL_KEY_CONTEXT, DETAIL_MIN_WIDTH,
    HISTORY_INITIAL_WIDTH, HISTORY_KEY_CONTEXT, HISTORY_MIN_WIDTH, SelectFirstCommit,
    SelectLastCommit, SelectNextCommit, SelectPreviousCommit, ShowNextChange, ShowNextFile,
    ShowPreviousChange, ShowPreviousFile,
};

/// The workspace context shown while no review source is open.
const NO_REPOSITORY: &str = "No repository";

/// The one production action in an empty workspace.
const SAMPLE_ACTION: &str = "Open sample review";

/// The disclosure that separates the bundled sample from a real repository.
const SAMPLE_NOTICE: &str = "Sample data";

const HISTORY_PANE_TITLE: &str = "History";
const HISTORY_EMPTY_TITLE: &str = "No commits yet";
const HISTORY_EMPTY_DESCRIPTION: &str =
    "Open the sample review to explore the workspace with sample commits.";

const DETAIL_PANE_TITLE: &str = "Details";
const DETAIL_EMPTY_TITLE: &str = "No commit selected";
const DETAIL_EMPTY_DESCRIPTION: &str =
    "Select a commit in History to review its message and changes.";

/// The application's root view.
///
/// It composes, rather than owns, the review: the active source and selected
/// comparison are workspace state, the commit list is a region of it, and the
/// retained Diff state belongs to [`ReviewDetail`]. It also composes the
/// extension host without owning its runtime; an approved plugin view is one
/// bounded region of the detail pane.
pub struct Proofread {
    /// The retained divider position and pane sizes of the workspace split.
    split: Entity<ResizableState>,
    /// Keyboard ownership of the history pane.
    history_focus: FocusHandle,
    /// Keyboard ownership of the detail pane.
    detail_focus: FocusHandle,
    /// The comparison detail region and its retained Diff state.
    detail: Entity<ReviewDetail>,
    /// The open sample review, when one has been opened.
    review: Option<SampleReview>,
    /// The persistent selected comparison, by its stable identity.
    selected: Option<ComparisonId>,
    /// Extension lifecycle and approval state.
    extensions: Entity<ExtensionHost>,
    /// The bounded region an approved plugin view draws in.
    plugin_slot: Entity<PluginSlot>,
}

impl Proofread {
    /// Create the root view with the production extension locations.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_sources(ExtensionSources::from_environment(), window, cx)
    }

    /// Create the root view with explicit extension sources.
    ///
    /// This is the composition seam [`crate::open_with`] uses; the window, the
    /// review, and the extension host are the production ones either way.
    pub(crate) fn with_sources(
        sources: ExtensionSources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let history_focus = cx.focus_handle().tab_stop(true);
        let detail_focus = cx.focus_handle().tab_stop(true);
        // Reviewing starts in the history list; the focus must be owned
        // explicitly rather than left to whichever control happens to exist.
        history_focus.focus(window, cx);
        let extensions = cx.new(|cx| ExtensionHost::new(sources, cx));
        let plugin_slot = cx.new(|cx| PluginSlot::new(extensions.clone(), cx));
        let detail = {
            let extensions = extensions.clone();
            cx.new(|cx| ReviewDetail::new(extensions, cx))
        };
        Self {
            split: cx.new(|_| ResizableState::default()),
            history_focus,
            detail_focus,
            detail,
            review: None,
            selected: None,
            extensions,
            plugin_slot,
        }
    }

    /// The composed extension host, for callers that need its lifecycle state.
    pub fn extensions(&self) -> &Entity<ExtensionHost> {
        &self.extensions
    }

    /// Open the built-in sample review and select its first commit.
    ///
    /// The sample is bundled data, and its source provenance makes the chrome
    /// say so; this never claims a repository was opened.
    fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.is_some() {
            return;
        }
        let review = SampleReview::new();
        let first = review
            .commits()
            .first()
            .map(|commit| commit.comparison().id().clone());
        self.review = Some(review);
        // The command may have been activated from the keyboard: move the
        // keyboard owner into the review, at the commit list.
        self.history_focus.focus(window, cx);
        match first {
            Some(id) => self.select_comparison(id, cx),
            None => cx.notify(),
        }
    }

    /// Select one comparison and show it in the detail region.
    fn select_comparison(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        let Some(commit) = self
            .review
            .as_ref()
            .and_then(|review| review.commit(&id))
            .cloned()
        else {
            return;
        };
        if self.selected.as_ref() == Some(&id) && self.detail.read(cx).is_showing(&id) {
            return;
        }
        self.selected = Some(id);
        self.detail
            .update(cx, |detail, cx| detail.show(commit.comparison(), cx));
        cx.notify();
    }

    fn select_previous_commit(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let previous = self
            .review
            .as_ref()
            .and_then(|review| review.commit_before(&selected))
            .map(|commit| commit.comparison().id().clone());
        if let Some(id) = previous {
            self.select_comparison(id, cx);
        }
    }

    fn select_next_commit(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let next = self
            .review
            .as_ref()
            .and_then(|review| review.commit_after(&selected))
            .map(|commit| commit.comparison().id().clone());
        if let Some(id) = next {
            self.select_comparison(id, cx);
        }
    }

    fn select_first_commit(&mut self, cx: &mut Context<Self>) {
        let first = self
            .review
            .as_ref()
            .and_then(|review| review.commits().first())
            .map(|commit| commit.comparison().id().clone());
        if let Some(id) = first {
            self.select_comparison(id, cx);
        }
    }

    fn select_last_commit(&mut self, cx: &mut Context<Self>) {
        let last = self
            .review
            .as_ref()
            .and_then(|review| review.commits().last())
            .map(|commit| commit.comparison().id().clone());
        if let Some(id) = last {
            self.select_comparison(id, cx);
        }
    }

    fn selected_commit(&self) -> Option<&SampleCommit> {
        let selected = self.selected.as_ref()?;
        self.review.as_ref()?.commit(selected)
    }

    fn render_chrome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let context = self
            .review
            .as_ref()
            .map_or(NO_REPOSITORY, |review| review.source().title());
        let is_sample = self
            .review
            .as_ref()
            .is_some_and(|review| review.source().provenance() == SourceProvenance::Sample);
        div()
            .id("proofread-titlebar")
            .test_support()
            .flex_shrink_0()
            .h_10()
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.font_family.clone())
            .child(
                div()
                    .id("proofread-title")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(APP_NAME)
                    .text_sm()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .id("proofread-context")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(context.to_owned())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(context.to_owned()),
            )
            .when(is_sample, |this| {
                this.child(
                    div()
                        .id("proofread-sample-notice")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(SAMPLE_NOTICE)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(SAMPLE_NOTICE),
                )
            })
            .child(div().flex_1())
            .when(self.review.is_none(), |this| {
                this.child(
                    Button::new("proofread-open-sample")
                        .label(SAMPLE_ACTION)
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
                )
            })
            .child(
                Button::new("proofread-plugins")
                    .small()
                    .ghost()
                    .label("Plugins…")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.extensions
                            .update(cx, |host, cx| host.open_catalog(window, cx));
                    })),
            )
    }

    fn render_history_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.review {
            Some(review) => div()
                .id("proofread-history-body")
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(history::commit_list(
                    review,
                    self.selected.as_ref(),
                    cx.listener(|this, id: &ComparisonId, _, cx| {
                        this.select_comparison(id.clone(), cx)
                    }),
                    cx,
                ))
                .into_any_element(),
            None => render_empty_body(
                EmptySpec {
                    id: "proofread-history-empty",
                    icon: IconName::FolderOpen,
                    title: HISTORY_EMPTY_TITLE,
                    description: HISTORY_EMPTY_DESCRIPTION,
                },
                "proofread-history-body",
            ),
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-history-pane",
                header_id: "proofread-history-header",
                title: HISTORY_PANE_TITLE,
                focus: &self.history_focus,
                key_context: HISTORY_KEY_CONTEXT,
                trailing: None,
            },
            body,
            cx,
        )
        .on_action(
            cx.listener(|this, _: &SelectPreviousCommit, _, cx| this.select_previous_commit(cx)),
        )
        .on_action(cx.listener(|this, _: &SelectNextCommit, _, cx| this.select_next_commit(cx)))
        .on_action(cx.listener(|this, _: &SelectFirstCommit, _, cx| this.select_first_commit(cx)))
        .on_action(cx.listener(|this, _: &SelectLastCommit, _, cx| this.select_last_commit(cx)))
    }

    fn render_detail_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.selected_commit() {
            Some(commit) => div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_metadata(commit, cx))
                .child(self.comparison_region(window))
                // The plugin is an independent bounded region: approving one
                // adds it below the comparison rather than replacing it.
                .child(self.plugin_slot.clone())
                .into_any_element(),
            None => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(render_empty_body(
                    EmptySpec {
                        id: "proofread-detail-empty",
                        icon: IconName::FileText,
                        title: DETAIL_EMPTY_TITLE,
                        description: DETAIL_EMPTY_DESCRIPTION,
                    },
                    "proofread-detail-body",
                ))
                .child(self.plugin_slot.clone())
                .into_any_element(),
        };
        render_pane(
            PaneSpec {
                pane_id: "proofread-detail-pane",
                header_id: "proofread-detail-header",
                title: DETAIL_PANE_TITLE,
                focus: &self.detail_focus,
                key_context: DETAIL_KEY_CONTEXT,
                trailing: self
                    .detail
                    .read(cx)
                    .has_comparison()
                    .then(|| self.render_comparison_tools(cx)),
            },
            body,
            cx,
        )
        .on_action(cx.listener(|this, _: &ShowPreviousFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextFile, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_file(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowPreviousChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_previous_change(cx))
        }))
        .on_action(cx.listener(|this, _: &ShowNextChange, _, cx| {
            this.detail
                .update(cx, |detail, cx| detail.show_next_change(cx))
        }))
    }

    /// The comparison-tool selection surface in the detail header.
    ///
    /// The built-in text tool is always present, so the workspace works with no
    /// plugin. A loaded plugin's contributions appear beside it and are
    /// selected explicitly; choosing one asks the host to compute the current
    /// comparison, and choosing text returns to the built-in presentation.
    fn render_comparison_tools(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (tools, selection) = {
            let host = self.extensions.read(cx);
            (host.comparison_tools(), host.comparison_selection())
        };

        let mut group = ButtonGroup::new("proofread-comparison-tools")
            .compact()
            .outline()
            .child(
                Button::new("proofread-comparison-tool-text")
                    .xsmall()
                    .label("Text")
                    .selected(selection == ComparisonToolSelection::Text)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.extensions.update(cx, |host, cx| {
                            host.select_comparison_tool(ComparisonToolSelection::Text, cx)
                        });
                    })),
            );
        for tool in tools {
            let id = tool.id().to_owned();
            let selected = selection.contribution() == Some(tool.id());
            group = group.child(
                Button::new(format!("proofread-comparison-tool/{id}"))
                    .xsmall()
                    .label(tool.title().to_owned())
                    .selected(selected)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let id = id.clone();
                        this.extensions.update(cx, |host, cx| {
                            host.select_comparison_tool(
                                ComparisonToolSelection::Plugin { contribution: id },
                                cx,
                            )
                        });
                    })),
            );
        }
        div()
            .id("proofread-comparison-tool-selector")
            .role(Role::Group)
            .test_support()
            .aria_label("Comparison tool")
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Compare"),
            )
            .child(group)
            .into_any_element()
    }

    /// The comparison region, with the height floor it keeps when a plugin
    /// slot shares the detail pane.
    fn comparison_region(&self, window: &Window) -> impl IntoElement {
        let _ = window;
        div()
            .id("proofread-comparison-region")
            .test_support()
            .flex()
            .flex_col()
            .flex_grow_1()
            .flex_shrink_0()
            .flex_basis(DETAIL_COMPARISON_MIN_HEIGHT)
            .min_h_0()
            .overflow_hidden()
            .child(self.detail.clone())
    }

    /// The selected commit's metadata and its explicit comparison target.
    fn render_metadata(&self, commit: &SampleCommit, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let metadata = commit.metadata();
        let comparison = commit.comparison();
        let target = format!(
            "{} → {}",
            comparison.original().label(),
            comparison.modified().label()
        );
        div()
            .id("proofread-commit-metadata")
            .role(Role::Group)
            .test_support()
            .aria_label(metadata.subject().to_owned())
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .id("proofread-commit-id")
                            .test_support()
                            .aria_label(metadata.short_id().to_owned())
                            .child(metadata.short_id().to_owned()),
                    )
                    .child(
                        div()
                            .id("proofread-commit-attribution")
                            .test_support()
                            .aria_label(format!(
                                "{} · {}",
                                metadata.author(),
                                metadata.authored_at()
                            ))
                            .child(format!(
                                "{} · {}",
                                metadata.author(),
                                metadata.authored_at()
                            )),
                    ),
            )
            .child(
                div()
                    .id("proofread-commit-subject")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(metadata.subject().to_owned())
                    .text_sm()
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(metadata.subject().to_owned()),
            )
            .child(
                div()
                    .id("proofread-commit-message")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(metadata.body().to_owned())
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(metadata.body().to_owned()),
            )
            .child(
                div()
                    .id("proofread-comparison-target")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(target.clone())
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(target),
            )
    }

    fn render_workspace(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Pane geometry is expressed in rems so it follows the application's
        // base font; the split itself owns clamping and distribution.
        let rem = window.rem_size();
        div()
            .id("proofread-workspace")
            .test_support()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                h_resizable("proofread-split")
                    .with_state(&self.split)
                    .child(
                        resizable_panel()
                            .size(HISTORY_INITIAL_WIDTH.to_pixels(rem))
                            .size_range(HISTORY_MIN_WIDTH.to_pixels(rem)..Pixels::MAX)
                            .child(self.render_history_pane(cx)),
                    )
                    .child(
                        resizable_panel()
                            .size_range(DETAIL_MIN_WIDTH.to_pixels(rem)..Pixels::MAX)
                            .child(self.render_detail_pane(window, cx)),
                    ),
            )
    }
}

impl Render for Proofread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_chrome(cx))
            .child(self.render_workspace(window, cx))
    }
}

/// The identity and focus contract of one workspace pane.
struct PaneSpec<'a> {
    pane_id: &'static str,
    header_id: &'static str,
    title: &'static str,
    /// The focus handle this pane owns as a tab stop.
    focus: &'a FocusHandle,
    /// The key context the pane's commands dispatch in.
    key_context: &'static str,
    /// A region-owned control bank at the trailing edge of the heading band.
    trailing: Option<gpui_kit::AnyElement>,
}

/// One pane: a heading band and a body owned by `body`.
fn render_pane(
    spec: PaneSpec<'_>,
    body: impl IntoElement,
    cx: &App,
) -> impl gpui_kit::StatefulInteractiveElement + IntoElement {
    let theme = cx.theme();
    div()
        .id(spec.pane_id)
        .role(Role::Region)
        .test_support()
        .track_focus(spec.focus)
        .tab_stop(true)
        // Own the visible focus on the pane surface itself: a tint needs no
        // inset, so focusing never shifts a pane's content and no ancestor
        // can clip it the way it would clip an outward ring.
        .focus(|style| style.bg(theme.muted))
        .key_context(spec.key_context)
        .aria_label(spec.title)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id(spec.header_id)
                .role(Role::Heading)
                .test_support()
                .aria_label(spec.title)
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_8()
                .px_3()
                .border_b_1()
                .border_color(theme.border)
                .font_family(theme.font_family.clone())
                .text_sm()
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(spec.title))
                .child(div().flex_1())
                .when_some(spec.trailing, |this, trailing| this.child(trailing)),
        )
        .child(body)
}

/// The identity and copy of one pane's empty state.
struct EmptySpec {
    id: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
}

/// One pane body holding only its centred empty state.
fn render_empty_body(spec: EmptySpec, body_id: &'static str) -> gpui_kit::AnyElement {
    div()
        .id(body_id)
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .id(spec.id)
                .role(Role::Group)
                .test_support()
                .aria_label(spec.title)
                .flex()
                .flex_1()
                .min_w_0()
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(gpui_kit::component::Icon::new(spec.icon)),
                            )
                            .title(EmptyTitle::new().child(spec.title))
                            .description(EmptyDescription::new().child(spec.description)),
                    ),
                ),
        )
        .into_any_element()
}
