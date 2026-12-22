//! What a changed file is shown as under its heading, over its text: a
//! picture, or what a plugin's viewer said of it.

use std::collections::HashMap;

use super::*;
use crate::answer::AnswerView;
use crate::picture::PictureView;

/// Wider than a card of words: two pictures stand beside each other in it.
const WIDTH: gpui_kit::Rems = proofread_theme::at_base(1100.);

#[derive(Clone, Debug, PartialEq)]
pub enum FileView {
    Reading,
    /// Why there is nothing to show, in a sentence.
    Failed(String),
    Picture(Entity<PictureView>),
    Answer(Entity<AnswerView>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownView {
    pub title: String,
    pub view: FileView,
}

pub type FileViews = HashMap<(ComparisonId, FileId), ShownView>;

/// What the diff draws of one file's view.
#[derive(Clone)]
pub(super) struct ViewCard {
    file: FileId,
    path: String,
    shown: ShownView,
    folded: bool,
}

pub(super) fn card_id(path: &str) -> ElementId {
    ElementId::Name(format!("proofread-file-view/{path}").into())
}

impl ViewCard {
    pub(super) fn id(&self) -> ElementId {
        card_id(&self.path)
    }

    pub(super) fn annotation(&self) -> DiffAnnotation {
        DiffAnnotation::file(self.id(), self.path.clone())
    }

    fn words(&self, cx: &App) -> String {
        match &self.shown.view {
            FileView::Reading => "Reading\u{2026}".to_owned(),
            FileView::Failed(problem) => problem.clone(),
            FileView::Picture(view) => view.read(cx).summary().to_owned(),
            FileView::Answer(view) => view.read(cx).summary().to_owned(),
        }
    }

    fn content(&self, cx: &App) -> Option<gpui_kit::AnyElement> {
        match &self.shown.view {
            FileView::Reading | FileView::Failed(_) => None,
            FileView::Picture(view) => Some(view.clone().into_any_element()),
            FileView::Answer(view) => view
                .read(cx)
                .has_parts()
                .then(|| view.clone().into_any_element()),
        }
    }

    fn render(&self, detail: &Entity<ReviewDetail>, cx: &App) -> gpui_kit::Div {
        let theme = cx.theme();
        let words = self.words(cx);
        let content = self.content(cx);
        let fold = content.is_some().then(|| self.fold_button(detail));
        let content = content.filter(|_| !self.folded);
        let card = div()
            .id(self.id())
            .role(Role::Group)
            .test_support()
            .aria_label(format!("{}: {words}", self.shown.title));
        let heading = proofread_ui_text::card::band(
            div(),
            proofread_theme::look(cx).panel,
            content.is_none(),
            cx,
        )
        .children(fold)
        .child(
            div()
                .flex_shrink_0()
                .font_medium()
                .child(self.shown.title.clone()),
        )
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .text_color(theme.muted_foreground)
                .child(words),
        );
        div().child(
            proofread_ui_text::card::frame(card, false, cx)
                .w_full()
                .max_w(WIDTH)
                .child(heading)
                .children(
                    content.map(|content| proofread_ui_text::card::part(true, cx).child(content)),
                ),
        )
    }

    pub(super) fn render_in_diff(
        &self,
        detail: &Entity<ReviewDetail>,
        cx: &App,
    ) -> gpui_kit::AnyElement {
        proofread_ui_text::card::ground_in_diff(cx)
            .child(self.render(detail, cx))
            .into_any_element()
    }

    fn fold_button(&self, detail: &Entity<ReviewDetail>) -> Button {
        let (detail, file, folded) = (detail.clone(), self.file.clone(), self.folded);
        let (icon, label) = if folded {
            (IconName::ChevronRight, "Open")
        } else {
            (IconName::ChevronDown, "Fold to one line")
        };
        Button::new(ElementId::Name(
            format!("proofread-file-view-fold/{}", self.path).into(),
        ))
        .small()
        .ghost()
        .icon(Icon::new(icon).size_3p5())
        .accessibility_label(format!("{label}: {}", self.shown.title))
        .tooltip(label)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            detail.update(cx, |detail, cx| {
                detail.view_folds.insert(file.clone(), !folded);
                cx.notify();
            });
        })
    }
}

impl ReviewDetail {
    pub fn set_file_views(&mut self, views: FileViews, cx: &mut Context<Self>) {
        if self.file_views != views {
            self.file_views = views;
            cx.notify();
        }
    }

    pub fn file_views(&self) -> &FileViews {
        &self.file_views
    }

    fn view_of(&self, file: &ShownFile) -> Option<ViewCard> {
        let comparison = self.comparison.as_ref()?.id().clone();
        let shown = self.file_views.get(&(comparison, file.file.clone()))?;
        Some(ViewCard {
            file: file.file.clone(),
            path: file.path.clone(),
            shown: shown.clone(),
            folded: self.view_is_folded(file),
        })
    }

    /// A lockfile's text is put away because nobody reads it; what is shown in
    /// its place is not. What the reviewer is done with is put away whole.
    fn view_is_folded(&self, file: &ShownFile) -> bool {
        if let Some(folded) = self.view_folds.get(&file.file) {
            return *folded;
        }
        let is_reviewed = self
            .coverage
            .as_ref()
            .filter(|view| view.mode.is_shown())
            .and_then(|view| view.marks.get(&file.file))
            .is_some_and(|mark| mark.is_reviewed());
        self.scroll.is_collapsed(&file.path)
            && (is_reviewed || !self.put_away.is_generated(&file.file))
    }

    pub(super) fn views_in_the_diff(&self) -> Vec<ViewCard> {
        if self.file_views.is_empty() {
            return Vec::new();
        }
        let shown = self.shown.iter().flat_map(|shown| &shown.files);
        shown
            .filter(|file| !self.cards_are_in_the_notice(&file.path))
            .filter_map(|file| self.view_of(file))
            .collect()
    }

    pub(super) fn notice_view(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let mut card = self.view_of(self.selected()?)?;
        // Nothing else of the file is on screen: only its own button folds it.
        card.folded = self.view_folds.get(&card.file).copied().unwrap_or_default();
        Some(card.render(&cx.entity(), cx).into_any_element())
    }
}
