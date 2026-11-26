//! The review detail region: one comparison's changes in GPUI Kit's Diff.
//!
//! The detail owns its retained [`DiffState`] outside render, selects a
//! comparison tool through [`proofread_review::ComparisonTools`], and keeps
//! file and change navigation in review identity terms: a file index within
//! the comparison and a changed group within that file. The Diff component
//! owns the viewport and its scrolling; this region asks it to reveal a file
//! header or a changed source line.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::Button,
    button::ButtonVariants as _, diff::Diff, diff::DiffFile, diff::DiffLinePosition,
    diff::DiffSide, diff::DiffState, scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, div,
};
use proofread_extensions::ExtensionHost;
use proofread_review::{Comparison, ComparisonId, ComparisonTools, FileId};

use crate::presentation::{ComparisonPresentation, ShownFile, UnsupportedFile};

/// The comparison currently displayed, with its selected file and change.
#[derive(Clone, Debug)]
struct ShownComparison {
    files: Vec<ShownFile>,
    selected_file: usize,
    selected_change: usize,
}

/// The compact navigation state rendered in the detail's caption band.
#[derive(Clone, Debug)]
struct NavState {
    file: usize,
    file_count: usize,
    change: usize,
    change_count: usize,
}

/// The comparison detail region.
pub struct ReviewDetail {
    /// The retained Diff component state; one state shows every file of the
    /// current comparison and owns its scrolling.
    diff: Entity<DiffState>,
    /// The tools a comparison is presented through, shared with the background
    /// executor so a repository comparison is never prepared on the UI thread.
    tools: Arc<ComparisonTools>,
    /// The plugin lifecycle and comparison bridge. The detail owns which
    /// presentation is selected; the host owns the contribution inventory,
    /// the request, and the result.
    extensions: Entity<ExtensionHost>,
    _extensions_subscription: Subscription,
    /// The comparison currently displayed, retained so file navigation can
    /// tell the host which explicitly selected artifact it is comparing.
    comparison: Option<Comparison>,
    /// The file the host has already been told about; navigating within one
    /// file must not start a new plugin request.
    observed_file: Option<FileId>,
    unsupported: Vec<UnsupportedFile>,
    shown: Option<ShownComparison>,
    /// The comparison whose presentation is being prepared off the UI thread.
    pending: Option<ComparisonId>,
    error: Option<String>,
}

impl ReviewDetail {
    /// Creates the detail region with an empty, split-mode Diff.
    ///
    /// The extension host is composed in rather than owned: this region asks
    /// it which plugin tools exist and records the user's selection, while the
    /// host keeps the plugin lifecycle and the comparison request.
    pub fn new(
        extensions: Entity<ExtensionHost>,
        tools: Arc<ComparisonTools>,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff = cx.new(|cx| {
            DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_mode(gpui_kit::component::diff::DiffMode::Split)
        });
        let subscription = cx.observe(&extensions, |_, _, cx| cx.notify());
        Self {
            diff,
            tools,
            extensions,
            _extensions_subscription: subscription,
            comparison: None,
            observed_file: None,
            unsupported: Vec::new(),
            shown: None,
            pending: None,
            error: None,
        }
    }

    /// Whether the region has something to say before a comparison is shown:
    /// a comparison being prepared, or one that could not be prepared.
    ///
    /// The window asks this so a failure or a wait is stated where the
    /// comparison would be, instead of hiding behind the region's empty state.
    pub(crate) fn has_status(&self) -> bool {
        self.pending.is_some() || self.error.is_some()
    }

    /// Whether a comparison is currently displayed.
    ///
    /// The comparison-tool choice belongs to a shown comparison; before one is
    /// selected there is no object for the choice to act on.
    pub fn has_comparison(&self) -> bool {
        self.shown.is_some()
    }

    /// Display a comparison's changes, selecting its first file and change.
    ///
    /// The tool is chosen through the comparison contract; a comparison no
    /// registered tool supports, or a patch the Diff component cannot parse,
    /// is reported instead of showing stale changes.
    pub fn show(&mut self, comparison: &Comparison, cx: &mut Context<Self>) {
        // The same identities with different content are a different
        // comparison: a source may answer again for the same comparison id
        // (a plugin's fixture data changed, for instance), and the detail must
        // show what the source now supplies rather than the earlier copy.
        if self.comparison.as_ref() == Some(comparison) {
            return;
        }
        self.pending = None;
        self.reset(cx);
        // Ownership starts at the comparison boundary: any request or result
        // that belonged to the replaced comparison is invalidated before the
        // fallible presentation work below, so a failure or an empty
        // comparison cannot leave plugin work alive under new detail state.
        self.extensions
            .update(cx, |host, cx| host.observe_comparison(comparison, None, cx));

        match ComparisonPresentation::prepare(comparison, &self.tools) {
            Ok(presentation) => self.present(comparison, presentation, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    /// Show that a comparison is being prepared, and invalidate what came before.
    ///
    /// A repository comparison is read and diffed on the background executor.
    /// The previous comparison, its navigation, and the plugin work that
    /// belonged to it are discarded *before* that fallible work starts, so a
    /// late failure or an empty result cannot leave an older presentation live.
    pub(crate) fn begin_comparison(&mut self, comparison: &ComparisonId, cx: &mut Context<Self>) {
        self.reset(cx);
        self.pending = Some(comparison.clone());
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        cx.notify();
    }

    /// Show a comparison already prepared off the UI thread.
    ///
    /// The caller has already checked that this result belongs to the
    /// comparison the workspace currently shows; the detail still takes
    /// ownership of the comparison from the boundary inwards.
    pub(crate) fn show_prepared(
        &mut self,
        comparison: &Comparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        self.pending = None;
        self.reset(cx);
        self.extensions
            .update(cx, |host, cx| host.observe_comparison(comparison, None, cx));
        self.present(comparison, presentation, cx);
    }

    /// Report that the selected comparison could not be prepared.
    pub(crate) fn show_problem(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.pending = None;
        self.reset(cx);
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        self.fail(message, cx);
    }

    /// Drop the displayed comparison while keeping the plugin boundary honest.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
        self.comparison = None;
        self.observed_file = None;
        self.unsupported.clear();
        self.error = None;
        self.diff
            .update(cx, |state, cx| state.set_files(Vec::new(), cx));
    }

    /// Apply a prepared presentation to the detail region.
    fn present(
        &mut self,
        comparison: &Comparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        self.unsupported = presentation.unsupported().to_vec();
        self.diff
            .update(cx, |state, cx| state.set_files(presentation.files(), cx));
        self.comparison = Some(comparison.clone());
        self.shown = Some(ShownComparison {
            files: presentation.shown(),
            selected_file: 0,
            selected_change: 0,
        });
        // The host receives the comparison and the explicitly selected file:
        // it never chooses a different file on its own.
        self.observe_current_file(cx);
        cx.notify();
    }

    /// Leave the current comparison without a replacement.
    ///
    /// Switching review sources discards the comparison they were showing, and
    /// the plugin work that belonged to it: an answer for a comparison the
    /// workspace no longer displays may not stay live.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.reset(cx);
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        cx.notify();
    }

    /// Tell the host which comparison and explicit file the detail is showing.
    fn observe_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        let Some(file) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.get(shown.selected_file))
            .map(|file| file.file.clone())
        else {
            return;
        };
        if self.observed_file.as_ref() == Some(&file) {
            return;
        }
        self.observed_file = Some(file.clone());
        self.extensions.update(cx, |host, cx| {
            host.observe_comparison(&comparison, Some(&file), cx)
        });
    }

    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.reset(cx);
        self.error = Some(message.into());
        cx.notify();
    }

    /// Reveal the next changed group, moving into the next file at its end.
    pub fn show_next_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(1, cx);
    }

    /// Reveal the previous changed group, moving into the previous file at its
    /// start.
    pub fn show_previous_change(&mut self, cx: &mut Context<Self>) {
        self.step_change(-1, cx);
    }

    /// Reveal the next file's first change.
    pub fn show_next_file(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if shown.selected_file + 1 >= shown.files.len() {
            return;
        }
        shown.selected_file += 1;
        shown.selected_change = 0;
        self.reveal_file(cx);
    }

    /// Reveal one changed file selected by its stable identity.
    ///
    /// Group navigation resolves a file by identity, so a reference to a file
    /// this comparison no longer contains is refused rather than clamped to
    /// whichever file now sits at that position. Returns whether the file is
    /// part of the displayed comparison.
    pub fn select_file(&mut self, file: &FileId, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.shown.as_mut() else {
            return false;
        };
        let Some(index) = shown.files.iter().position(|held| &held.file == file) else {
            return false;
        };
        shown.selected_file = index;
        shown.selected_change = 0;
        self.reveal_file(cx);
        true
    }

    /// Reveal the previous file's first change.
    pub fn show_previous_file(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if shown.selected_file == 0 {
            return;
        }
        shown.selected_file -= 1;
        shown.selected_change = 0;
        self.reveal_file(cx);
    }

    fn step_change(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return;
        };
        let count = file.changes.len();
        let target = shown.selected_change as isize + delta;
        if (0..count as isize).contains(&target) {
            shown.selected_change = target as usize;
        } else if target < 0 {
            if shown.selected_file == 0 {
                return;
            }
            shown.selected_file -= 1;
            let count = shown.files[shown.selected_file].changes.len();
            shown.selected_change = count.saturating_sub(1);
        } else {
            if shown.selected_file + 1 >= shown.files.len() {
                return;
            }
            shown.selected_file += 1;
            shown.selected_change = 0;
        }
        self.reveal_change(cx);
    }

    fn reveal_file(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        if let Some(file) = shown.files.get(shown.selected_file)
            && file.unsupported.is_none()
        {
            let path = file.path.clone();
            self.diff
                .update(cx, |state, cx| state.scroll_to_file(&path, cx));
        }
        self.observe_current_file(cx);
        cx.notify();
    }

    fn reveal_change(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let Some(file) = shown.files.get(shown.selected_file) else {
            return;
        };
        // A file with no changed group (an artifact the text presentation
        // cannot show) has nothing to scroll to, but selecting it is still a
        // real navigation step: the caption and the explicit artifact the host
        // carries must follow it.
        if let Some(change) = file.changes.get(shown.selected_change) {
            // A pure insertion has no original line and a pure deletion no
            // modified line; reveal whichever side the group actually touches.
            let position = if !change.modified().is_empty() {
                Some(DiffLinePosition::new(
                    file.path.clone(),
                    DiffSide::Modified,
                    change.modified().start(),
                ))
            } else if !change.original().is_empty() {
                Some(DiffLinePosition::new(
                    file.path.clone(),
                    DiffSide::Original,
                    change.original().start(),
                ))
            } else {
                None
            };
            if let Some(position) = position {
                self.diff
                    .update(cx, |state, cx| state.scroll_to_line(position, cx));
            }
        }
        // Moving to another file is an explicit artifact selection too.
        self.observe_current_file(cx);
        cx.notify();
    }

    fn nav_state(&self) -> Option<NavState> {
        let shown = self.shown.as_ref()?;
        let change_count = shown
            .files
            .get(shown.selected_file)
            .map_or(0, |file| file.changes.len());
        Some(NavState {
            file: shown.selected_file + 1,
            file_count: shown.files.len(),
            change: shown.selected_change + 1,
            change_count,
        })
    }

    fn render_nav(&self, nav: NavState, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let has_previous_file = nav.file > 1;
        let has_next_file = nav.file < nav.file_count;
        let has_previous_change = nav.change > 1 || nav.file > 1;
        let has_next_change = nav.change < nav.change_count || nav.file < nav.file_count;
        let file_label = format!("File {} of {}", nav.file, nav.file_count);
        let selected = self
            .shown
            .as_ref()
            .and_then(|shown| shown.files.get(shown.selected_file));
        let selected_unsupported = selected.is_some_and(|file| file.unsupported.is_some());
        // A file can change without a changed text line: a pure rename, a
        // mode-only change, or a created empty file. The tool states what
        // changed in one line, and the caption must not claim nothing changed.
        let summary = selected.and_then(|file| file.summary.clone());
        let change_label = if selected_unsupported {
            "Not shown as text".to_owned()
        } else if nav.change_count == 0 {
            summary
                .clone()
                .unwrap_or_else(|| "No text changes".to_owned())
        } else {
            format!("Change {} of {}", nav.change, nav.change_count)
        };
        div()
            .id("proofread-detail-caption")
            .test_support()
            .flex_shrink_0()
            .h_9()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(muted)
            .child(nav_button(
                "proofread-previous-file",
                IconName::ChevronLeft,
                "Previous file",
                has_previous_file,
                cx.listener(|this, _, _, cx| this.show_previous_file(cx)),
            ))
            .child(nav_button(
                "proofread-next-file",
                IconName::ChevronRight,
                "Next file",
                has_next_file,
                cx.listener(|this, _, _, cx| this.show_next_file(cx)),
            ))
            .child(
                div()
                    .id("proofread-file-indicator")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(file_label.clone())
                    .child(file_label),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("proofread-change-indicator")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(change_label.clone())
                    .min_w_0()
                    .truncate()
                    .child(change_label),
            )
            .child(nav_button(
                "proofread-previous-change",
                IconName::ChevronUp,
                "Previous change",
                has_previous_change,
                cx.listener(|this, _, _, cx| this.show_previous_change(cx)),
            ))
            .child(nav_button(
                "proofread-next-change",
                IconName::ChevronDown,
                "Next change",
                has_next_change,
                cx.listener(|this, _, _, cx| this.show_next_change(cx)),
            ))
    }
}

/// One compact icon button with an accessible name and tooltip.
fn nav_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .icon(Icon::new(icon))
        .xsmall()
        .ghost()
        .tooltip(label)
        .accessibility_label(label)
        .disabled(!enabled)
        .on_click(on_click)
}

impl Render for ReviewDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut root = div()
            .id("proofread-detail-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .text_color(theme.foreground);
        if let Some(pending) = &self.pending {
            let _ = pending;
            return root.child(
                div()
                    .id("proofread-comparison-loading")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Preparing this comparison…")
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Preparing this comparison…"),
            );
        }
        if let Some(error) = &self.error {
            return root.child(
                div()
                    .id("proofread-detail-error")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(error.clone())
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(error.clone()),
            );
        }
        let Some(nav) = self.nav_state() else {
            return root;
        };
        // A comparison with no changed files is an answer, not a missing one:
        // say so instead of drawing an empty diff with a file counter.
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.files.is_empty())
        {
            return root.child(
                div()
                    .id("proofread-comparison-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("This comparison has no changed files.")
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("This comparison has no changed files."),
            );
        }
        root = root.child(self.render_nav(nav, cx));
        if !self.unsupported.is_empty() {
            root = root.child(self.render_unsupported(cx));
        }
        root.child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(Diff::new(&self.diff)),
        )
    }
}

impl ReviewDetail {
    /// A bounded band naming each file the built-in text comparison cannot
    /// show. It is a fact about the artifact, not an empty or unchanged diff.
    fn render_unsupported(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut rows = div()
            .flex()
            .flex_col()
            .gap_1()
            .max_h_20()
            .overflow_y_scrollbar();
        for unsupported in &self.unsupported {
            rows = rows.child(
                div()
                    .id(format!(
                        "proofread-unsupported-artifact/{}",
                        unsupported.file.as_str()
                    ))
                    .role(Role::Status)
                    .test_support()
                    .aria_label(unsupported.summary.clone())
                    .child(unsupported.summary.clone()),
            );
        }
        // The observed element is the band itself: a scroll owner wraps its
        // element, so the band's id must not sit inside it.
        div()
            .id("proofread-unsupported-artifacts")
            .role(Role::Group)
            .test_support()
            .aria_label("Artifacts not shown as text")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(rows)
    }
}
