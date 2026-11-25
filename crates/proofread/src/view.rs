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
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};
use proofread_extensions::{ComparisonToolSelection, ExtensionHost, ExtensionSources, PluginSlot};
use proofread_review::{Comparison, ComparisonId, ReviewMetadata, SourceProvenance};
use proofread_sample::{SampleCommit, SampleReview};

use crate::detail::ReviewDetail;
use crate::history;
use crate::review_source::{self, ActiveSource, ReviewSection};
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

/// The disclosure that separates extension-supplied data from a repository.
const EXTENSION_NOTICE: &str = "Extension data";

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
    /// The opened built-in sample, retained while another source is shown.
    sample: Option<SampleReview>,
    /// The source the workspace is showing; `None` before one is opened.
    active: Option<ActiveSource>,
    /// The persistent selected comparison, by its stable identity.
    selected: Option<ComparisonId>,
    /// Extension lifecycle and approval state.
    extensions: Entity<ExtensionHost>,
    /// The bounded region an approved plugin view draws in.
    plugin_slot: Entity<PluginSlot>,
    /// The root re-renders when the host's forge providers or reviews change.
    _extensions_subscription: Subscription,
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
        // The chrome's source selector and the history list both read the
        // host, so the root observes it: a declared provider, an arriving
        // review set, and an unload are all visible without another event.
        let subscription = cx.observe(&extensions, |_, _, cx| cx.notify());
        Self {
            split: cx.new(|_| ResizableState::default()),
            history_focus,
            detail_focus,
            detail,
            sample: None,
            active: None,
            selected: None,
            extensions,
            plugin_slot,
            _extensions_subscription: subscription,
        }
    }

    /// The composed extension host, for callers that need its lifecycle state.
    pub fn extensions(&self) -> &Entity<ExtensionHost> {
        &self.extensions
    }

    /// Open the built-in sample review and select its first commit.
    ///
    /// The sample is bundled data, and its source provenance makes the chrome
    /// say so; this never claims a repository was opened. Opening it again
    /// after another source is the built-in recovery path.
    fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = {
            let review = self.sample.get_or_insert_with(SampleReview::new);
            review
                .commits()
                .first()
                .map(|commit| commit.comparison().id().clone())
        };
        self.enter_source(ActiveSource::Sample, window, cx);
        match first {
            Some(id) => self.select_comparison(id, cx),
            None => cx.notify(),
        }
    }

    /// Switch the workspace to the built-in sample source.
    fn select_sample_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(ActiveSource::Sample) {
            return;
        }
        self.open_sample(window, cx);
    }

    /// Switch the workspace to a forge provider the loaded plugin declared.
    ///
    /// Selecting the source asks the plugin for its reviews through the forge
    /// bridge. The previous source's comparison, and the plugin work that
    /// belonged to it, is discarded first: an answer for another comparison
    /// may not stay live under this one.
    fn select_forge_source(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        let declared = self
            .extensions
            .read(cx)
            .forge_providers()
            .iter()
            .any(|entry| entry.id() == provider);
        if !declared {
            return;
        }
        self.enter_source(
            ActiveSource::Forge {
                provider: provider.to_owned(),
            },
            window,
            cx,
        );
        self.extensions
            .update(cx, |host, cx| host.request_forge_reviews(provider, cx));
        cx.notify();
    }

    /// Display `source`, clearing the comparison the previous one showed.
    fn enter_source(&mut self, source: ActiveSource, window: &mut Window, cx: &mut Context<Self>) {
        self.active = Some(source);
        self.selected = None;
        self.detail.update(cx, |detail, cx| detail.clear(cx));
        // The command may have been activated from the keyboard: move the
        // keyboard owner into the review, at the comparison list.
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    /// One comparison of the active source, by its stable identity.
    fn comparison_for(&self, id: &ComparisonId, cx: &App) -> Option<Comparison> {
        match &self.active {
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()?
                .commit(id)
                .map(|commit| commit.comparison().clone()),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return None;
                }
                host.forge_reviews()?.comparison(id).cloned()
            }
            None => None,
        }
    }

    /// Select one comparison and show it in the detail region.
    ///
    /// The identity is the workspace's selection parameter regardless of which
    /// source supplied the comparison. The detail decides whether the content
    /// it already shows is the same comparison.
    fn select_comparison(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison_for(&id, cx) else {
            return;
        };
        self.selected = Some(id);
        self.detail
            .update(cx, |detail, cx| detail.show(&comparison, cx));
        cx.notify();
    }

    /// The history list's sections for the active source.
    fn sections(&self, cx: &App) -> Vec<ReviewSection> {
        match &self.active {
            None => Vec::new(),
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()
                .map(review_source::sample_sections)
                .unwrap_or_default(),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return Vec::new();
                }
                host.forge_reviews()
                    .map(|reviews| review_source::forge_sections(&reviews))
                    .unwrap_or_default()
            }
        }
    }

    /// The selectable comparisons of the active source, in display order.
    fn comparison_order(&self, cx: &App) -> Vec<ComparisonId> {
        review_source::comparison_ids(&self.sections(cx))
    }

    fn select_previous_commit(&mut self, cx: &mut Context<Self>) {
        let order = self.comparison_order(cx);
        let target = match self
            .selected
            .as_ref()
            .and_then(|id| order.iter().position(|candidate| candidate == id))
        {
            Some(index) => index.checked_sub(1).and_then(|at| order.get(at).cloned()),
            None => order.first().cloned(),
        };
        if let Some(id) = target {
            self.select_comparison(id, cx);
        }
    }

    fn select_next_commit(&mut self, cx: &mut Context<Self>) {
        let order = self.comparison_order(cx);
        let target = match self
            .selected
            .as_ref()
            .and_then(|id| order.iter().position(|candidate| candidate == id))
        {
            Some(index) => order.get(index + 1).cloned(),
            None => order.first().cloned(),
        };
        if let Some(id) = target {
            self.select_comparison(id, cx);
        }
    }

    fn select_first_commit(&mut self, cx: &mut Context<Self>) {
        let first = self.comparison_order(cx).into_iter().next();
        if let Some(id) = first {
            self.select_comparison(id, cx);
        }
    }

    fn select_last_commit(&mut self, cx: &mut Context<Self>) {
        let last = self.comparison_order(cx).pop();
        if let Some(id) = last {
            self.select_comparison(id, cx);
        }
    }

    /// The comparison the detail region is showing, with its source metadata.
    fn selected_entry(&self, cx: &App) -> Option<SelectedEntry> {
        let id = self.selected.as_ref()?;
        match &self.active {
            Some(ActiveSource::Sample) => self
                .sample
                .as_ref()?
                .commit(id)
                .cloned()
                .map(SelectedEntry::Sample),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return None;
                }
                let reviews = host.forge_reviews()?;
                review_source::review_of(&reviews, id).map(|(review, comparison)| {
                    SelectedEntry::Forge {
                        review: review.clone(),
                        comparison: comparison.clone(),
                    }
                })
            }
            None => None,
        }
    }

    /// The active source's title and provenance, for the chrome.
    fn source_identity(&self, cx: &App) -> (String, Option<SourceProvenance>) {
        match &self.active {
            None => (NO_REPOSITORY.to_owned(), None),
            Some(ActiveSource::Sample) => (
                proofread_sample::SAMPLE_SOURCE_TITLE.to_owned(),
                Some(SourceProvenance::Sample),
            ),
            Some(ActiveSource::Forge { provider }) => {
                let title = self
                    .extensions
                    .read(cx)
                    .forge_providers()
                    .iter()
                    .find(|entry| entry.id() == provider)
                    .map(|entry| entry.title().to_owned());
                match title {
                    Some(title) => (title, Some(SourceProvenance::Extension)),
                    None => (
                        format!("{provider} (not loaded)"),
                        Some(SourceProvenance::Extension),
                    ),
                }
            }
        }
    }

    fn render_chrome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (context, provenance) = self.source_identity(cx);
        let notice = match provenance {
            Some(SourceProvenance::Sample) => Some(("proofread-sample-notice", SAMPLE_NOTICE)),
            Some(SourceProvenance::Extension) => {
                Some(("proofread-extension-notice", EXTENSION_NOTICE))
            }
            _ => None,
        };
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
            .when_some(notice, |this, (id, label)| {
                this.child(
                    div()
                        .id(id)
                        .role(Role::Label)
                        .test_support()
                        .aria_label(label)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
            })
            .when_some(self.render_sources(cx), |this, sources| this.child(sources))
            .child(div().flex_1())
            .when(self.active != Some(ActiveSource::Sample), |this| {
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

    /// The history list for the active source, or the state that replaces it.
    ///
    /// Loading, empty, and error outcomes sit in this pane, beside the list
    /// they belong to, so waiting is never mistaken for no reviews and a
    /// failure is never mistaken for an empty source.
    fn history_body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.active {
            None => render_empty_body(
                EmptySpec {
                    id: "proofread-history-empty",
                    icon: IconName::FolderOpen,
                    title: HISTORY_EMPTY_TITLE,
                    description: HISTORY_EMPTY_DESCRIPTION,
                },
                "proofread-history-body",
            ),
            Some(ActiveSource::Sample) => match &self.sample {
                Some(review) => {
                    self.comparison_list_body(review_source::sample_sections(review), cx)
                }
                None => render_empty_body(
                    EmptySpec {
                        id: "proofread-history-empty",
                        icon: IconName::FolderOpen,
                        title: HISTORY_EMPTY_TITLE,
                        description: HISTORY_EMPTY_DESCRIPTION,
                    },
                    "proofread-history-body",
                ),
            },
            Some(ActiveSource::Forge { provider }) => {
                let provider = provider.clone();
                let (declared, title, error, selected, reviews) = {
                    let host = self.extensions.read(cx);
                    let providers = host.forge_providers();
                    let declared = providers.iter().find(|entry| entry.id() == provider);
                    (
                        declared.is_some(),
                        declared
                            .map(|entry| entry.title().to_owned())
                            .unwrap_or_else(|| provider.clone()),
                        host.forge_error(),
                        host.forge_selected(),
                        host.forge_reviews(),
                    )
                };
                if !declared {
                    return history_message(
                        "proofread-forge-unloaded",
                        &format!(
                            "The plugin that supplied {provider} is no longer loaded. \
                             Open the built-in sample review to continue."
                        ),
                        true,
                        true,
                        cx,
                    );
                }
                if let Some(error) = error {
                    return history_message(
                        "proofread-forge-error",
                        &format!("{title} could not supply reviews: {error}"),
                        true,
                        false,
                        cx,
                    );
                }
                if selected.as_deref() != Some(provider.as_str()) || reviews.is_none() {
                    return history_message(
                        "proofread-forge-loading",
                        &format!("Requesting reviews from {title}…"),
                        false,
                        false,
                        cx,
                    );
                }
                let reviews = reviews.expect("checked above");
                if reviews.is_empty() {
                    return history_message(
                        "proofread-forge-empty",
                        &format!("{title} supplied no reviews."),
                        false,
                        false,
                        cx,
                    );
                }
                self.comparison_list_body(review_source::forge_sections(&reviews), cx)
            }
        }
    }

    /// The scrolling comparison list of one source.
    fn comparison_list_body(
        &self,
        sections: Vec<ReviewSection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("proofread-history-body")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(history::comparison_list(
                &sections,
                self.selected.as_ref(),
                cx.listener(|this, id: &ComparisonId, _, cx| {
                    this.select_comparison(id.clone(), cx)
                }),
                cx,
            ))
            .into_any_element()
    }

    fn render_history_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.history_body(cx);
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
        let body = match self.selected_entry(cx) {
            Some(entry) => div()
                .id("proofread-detail-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_metadata(&entry, cx))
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

    /// The source selector: the built-in sample plus any loaded forge
    /// provider, activated by pointer or keyboard like every other command.
    ///
    /// The selector exists only when an extension contributes an alternative
    /// source, so the workspace without a plugin looks exactly as before.
    fn render_sources(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let providers = self.extensions.read(cx).forge_providers();
        if providers.is_empty() {
            return None;
        }
        let active_forge = match &self.active {
            Some(ActiveSource::Forge { provider }) => Some(provider.clone()),
            _ => None,
        };
        let active_sample = self.active == Some(ActiveSource::Sample);
        let mut group = ButtonGroup::new("proofread-sources")
            .compact()
            .outline()
            .child(
                Button::new("proofread-source-sample")
                    .xsmall()
                    .label("Sample review")
                    .selected(active_sample)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.select_sample_source(window, cx);
                    })),
            );
        for provider in providers {
            let id = provider.id().to_owned();
            let selected = active_forge.as_deref() == Some(id.as_str());
            group = group.child(
                Button::new(format!("proofread-source-forge/{id}"))
                    .xsmall()
                    .label(provider.title().to_owned())
                    .selected(selected)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let id = id.clone();
                        this.select_forge_source(&id, window, cx);
                    })),
            );
        }
        Some(
            div()
                .id("proofread-source-selector")
                .role(Role::Group)
                .test_support()
                .aria_label("Source")
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Source"),
                )
                .child(group)
                .into_any_element(),
        )
    }

    /// The selected entry's metadata band.
    fn render_metadata(&self, entry: &SelectedEntry, cx: &App) -> AnyElement {
        match entry {
            SelectedEntry::Sample(commit) => self.render_sample_metadata(commit, cx),
            SelectedEntry::Forge { review, comparison } => {
                render_forge_metadata(review, comparison, cx)
            }
        }
    }

    /// The selected sample commit's metadata and its comparison target.
    fn render_sample_metadata(&self, commit: &SampleCommit, cx: &App) -> AnyElement {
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
            .into_any_element()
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

/// The comparison the detail region is showing, with the metadata its source
/// supplied for it.
enum SelectedEntry {
    Sample(SampleCommit),
    Forge {
        review: ReviewMetadata,
        comparison: Comparison,
    },
}

/// A review source's identity and context, above the comparison it supplied.
///
/// This is the common detail band for extension-supplied reviews: the review's
/// identity, context, and the explicit snapshot pair are displayed, and the
/// comparison below them is drawn by the same detail region as any other.
fn render_forge_metadata(review: &ReviewMetadata, comparison: &Comparison, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let target = format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    );
    div()
        .id("proofread-review-metadata")
        .role(Role::Group)
        .test_support()
        .aria_label(review.title().to_owned())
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
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .id("proofread-review-id")
                        .test_support()
                        .aria_label(review.id().as_str().to_owned())
                        .child(review.id().as_str().to_owned()),
                ),
        )
        .child(
            div()
                .id("proofread-review-title")
                .role(Role::Heading)
                .test_support()
                .aria_label(review.title().to_owned())
                .text_sm()
                .font_medium()
                .text_color(theme.foreground)
                .child(review.title().to_owned()),
        )
        .child(
            div()
                .id("proofread-review-context")
                .role(Role::Label)
                .test_support()
                .aria_label(review.context().to_owned())
                .whitespace_normal()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(review.context().to_owned()),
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
        .into_any_element()
}

/// One history-pane message: loading, empty, a failure, or recovery.
fn history_message(
    id: &'static str,
    text: &str,
    alert: bool,
    recover: bool,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let mut column = div()
        .id(id)
        .role(if alert { Role::Alert } else { Role::Status })
        .test_support()
        .aria_label(text.to_owned())
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap_2()
        .p_3()
        .text_xs()
        .text_color(if alert {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(div().min_w_0().whitespace_normal().child(text.to_owned()));
    if recover {
        column = column.child(
            Button::new("proofread-forge-recover")
                .small()
                .outline()
                .label(SAMPLE_ACTION)
                .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
        );
    }
    div()
        .id("proofread-history-body")
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scrollbar()
        .child(column)
        .into_any_element()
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
