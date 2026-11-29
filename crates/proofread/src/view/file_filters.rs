//! Choosing and applying a plugin's file filter on the changed-file list.
//!
//! The list, its rows, the control that chooses a filter and the words that say
//! what it hides are the workspace's; a plugin only answers which files it
//! keeps. "All files" is always the first choice and always available, and
//! whatever happens to a filter (its plugin is disabled, its answer fails, the
//! review moves on) the list goes back to every file, says so, and touches
//! nothing else.

use std::collections::BTreeSet;

use gpui_kit::base::h_flex;
use proofread_extensions::{FileFilter, FilterState, FilterSubject};

use super::*;
use crate::filters::{self, Active, Facts, Hidden};

impl Proofread {
    /// The filters the loaded plugins offer, while the changed-file list is the
    /// navigator. A plugin that is not loaded (not approved, or disabled)
    /// offers none.
    pub(super) fn file_filters_offered(&self, cx: &App) -> Vec<FileFilter> {
        if !self.files_navigator(cx) {
            return Vec::new();
        }
        self.extensions.read(cx).file_filters()
    }

    /// A plugin's name as the reviewer reads it, falling back to its identity.
    pub(super) fn provider_name(&self, plugin: &str, cx: &App) -> String {
        self.extensions
            .read(cx)
            .entries()
            .iter()
            .find(|entry| entry.id() == plugin)
            .map_or_else(|| plugin.to_owned(), |entry| entry.name().to_owned())
    }

    fn facts_of(&self, entry: &crate::files::FileEntry, cx: &App) -> Facts {
        let detail = self.detail.read(cx);
        Facts {
            unreviewed: matches!(
                detail.file_mark(entry.id()),
                Some(crate::coverage::FileMark::Unreviewed)
            ),
            needs_look: matches!(
                detail.file_mark(entry.id()),
                Some(crate::coverage::FileMark::Earlier { .. })
            ),
            findings: detail.finding_count(entry.id()),
            updated: detail.changed_in_update(entry.path()),
        }
    }

    /// What the active filter hides.
    pub(super) fn hidden_by_filter(&self, cx: &App) -> Hidden {
        let detail = self.detail.read(cx);
        Hidden::of(
            detail
                .file_entries()
                .iter()
                .map(|entry| (detail.lists_file(entry.id()), self.facts_of(entry, cx))),
        )
    }

    /// Open the chooser of file filters.
    pub(super) fn open_file_filter_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_filters_offered(cx).is_empty() && self.review.file_filter.active.is_none() {
            return;
        }
        self.open_picker(PickerKind::Filter, window, cx);
    }

    /// The rows of the chooser: "All files" first, then each filter with the
    /// plugin that provides it.
    pub(super) fn filter_rows(&self, cx: &App) -> Vec<PickerRow> {
        let active = self
            .review
            .file_filter
            .active
            .as_ref()
            .map(|active| active.key.as_str());
        let mut rows = vec![PickerRow {
            id: "proofread-file-filter-choice/all".to_owned(),
            label: "Filter: All files".to_owned(),
            selected: active.is_none(),
            hint: None,
            choice: PickerChoice::Filter(None),
        }];
        for filter in self.file_filters_offered(cx) {
            let provider = self.provider_name(filter.plugin(), cx);
            rows.push(PickerRow {
                id: format!("proofread-file-filter-choice/{}", filter.key()),
                label: format!(
                    "Filter: {}",
                    filters::option_label(filter.title(), &provider)
                ),
                selected: active == Some(filter.key().as_str()),
                hint: None,
                choice: PickerChoice::Filter(Some(filter.key())),
            });
        }
        rows
    }

    /// Apply the filter the reviewer chose, or list every file again.
    pub(super) fn choose_file_filter(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.review.file_filter.note = None;
        let Some(key) = key else {
            if self.review.file_filter.active.is_some() {
                self.clear_file_filter(Some("All files are listed again.".to_owned()), cx);
            }
            return;
        };
        let Some(filter) = self
            .file_filters_offered(cx)
            .into_iter()
            .find(|filter| filter.key() == key)
        else {
            self.clear_file_filter(
                Some("That filter is not available: its plugin is not loaded.".to_owned()),
                cx,
            );
            return;
        };
        let provider = self.provider_name(filter.plugin(), cx);
        let subject = self
            .detail
            .read(cx)
            .comparison()
            .map(FilterSubject::of_comparison);
        let subject = match subject {
            Some(Ok(subject)) => subject,
            Some(Err(why)) => {
                self.review.file_filter.note = Some(format!(
                    "{} (plugin {provider}) was not asked: {why}.",
                    filter.title()
                ));
                cx.notify();
                return;
            }
            None => return,
        };
        self.review.file_filter.active = Some(Active {
            key: filter.key(),
            title: filter.title().to_owned(),
            provider,
            subject: subject.clone(),
            keeps: None,
        });
        let asked = self.extensions.update(cx, |host, cx| {
            host.ask_file_filter(&filter.key(), subject, cx)
        });
        if let Err(why) = asked {
            self.clear_file_filter(Some(format!("The filter could not be asked: {why}.")), cx);
            return;
        }
        cx.notify();
    }

    /// List every file again, with a note when there is something to say.
    fn clear_file_filter(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        self.review.file_filter.active = None;
        self.review.file_filter.note = note;
        self.detail
            .update(cx, |detail, cx| detail.set_listed_files(None, cx));
        self.extensions
            .update(cx, |host, cx| host.release_file_filter(cx));
        cx.notify();
    }

    /// Bring the list in step with what the host and the detail now hold: the
    /// filter's answer, its plugin going away, and the review moving to another
    /// comparison.
    pub(super) fn advance_file_filter(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.review.file_filter.active.as_ref() else {
            return;
        };
        if !self.files_navigator(cx) {
            self.clear_file_filter(None, cx);
            return;
        }
        let (key, title, provider) = (
            active.key.clone(),
            active.title.clone(),
            active.provider.clone(),
        );
        let (offered, state) = {
            let host = self.extensions.read(cx);
            (host.file_filters(), host.file_filter_state())
        };
        if !offered.iter().any(|filter| filter.key() == key) {
            self.clear_file_filter(
                Some(format!(
                    "The filter {title} went away with its plugin {provider}; all files are \
                     listed again."
                )),
                cx,
            );
            return;
        }
        let (pending, comparison) = {
            let detail = self.detail.read(cx);
            (detail.is_pending(), detail.comparison().cloned())
        };
        let Some(comparison) = comparison.filter(|_| !pending) else {
            return;
        };
        let subject = match FilterSubject::of_comparison(&comparison) {
            Ok(subject) => subject,
            Err(why) => {
                self.clear_file_filter(
                    Some(format!(
                        "The filter {title} (plugin {provider}) cannot read this review: {why}; \
                         all files are listed."
                    )),
                    cx,
                );
                return;
            }
        };
        let current = self
            .review
            .file_filter
            .active
            .as_ref()
            .map(|active| &active.subject);
        if current != Some(&subject) {
            // The review moved to another comparison: ask again about it. An
            // answer for the earlier one is refused by its generation.
            if let Some(active) = self.review.file_filter.active.as_mut() {
                active.subject = subject.clone();
                active.keeps = None;
            }
            self.detail
                .update(cx, |detail, cx| detail.set_listed_files(None, cx));
            let asked = self
                .extensions
                .update(cx, |host, cx| host.ask_file_filter(&key, subject, cx));
            if let Err(why) = asked {
                self.clear_file_filter(Some(format!("The filter could not be asked: {why}.")), cx);
            }
            return;
        }
        match state {
            FilterState::Ready {
                key: answered,
                comparison: for_comparison,
                keep,
            } if answered == key && for_comparison == comparison.id().as_str() => {
                let already = self
                    .review
                    .file_filter
                    .active
                    .as_ref()
                    .is_some_and(|active| active.keeps.is_some());
                if already {
                    return;
                }
                let keeps: BTreeSet<FileId> =
                    keep.iter().map(|id| FileId::new(id.as_str())).collect();
                if let Some(active) = self.review.file_filter.active.as_mut() {
                    active.keeps = Some(keeps.clone());
                }
                let comparison_id = comparison.id().clone();
                let moved = self.detail.update(cx, |detail, cx| {
                    detail.set_listed_files(Some((comparison_id, keeps)), cx)
                });
                self.review.file_filter.note = moved.map(|path| {
                    format!(
                        "The file you were on is hidden by the filter, so the selection moved to \
                         {path}. Show all brings every file back."
                    )
                });
                cx.notify();
            }
            FilterState::Failed {
                key: answered,
                comparison: for_comparison,
                message,
            } if answered == key && for_comparison == comparison.id().as_str() => {
                self.clear_file_filter(
                    Some(format!(
                        "The filter {title} (plugin {provider}) did not work: {message}. All files \
                         are listed."
                    )),
                    cx,
                );
            }
            _ => {}
        }
    }

    /// What the file picker says about the filter it is listing through.
    pub(super) fn file_filter_picker_line(&self, cx: &App) -> Option<String> {
        let active = self.review.file_filter.active.as_ref()?;
        let keeps = active.keeps.as_ref()?;
        let detail = self.detail.read(cx);
        let shown = detail
            .file_entries()
            .iter()
            .filter(|entry| keeps.contains(entry.id()))
            .count();
        Some(format!(
            "{} · {}",
            filters::summary(
                shown,
                detail.file_entries().len(),
                &active.title,
                &active.provider
            ),
            self.hidden_by_filter(cx).sentence()
        ))
    }

    /// The control and the words at the head of the changed-file list, or
    /// nothing while no filter is offered, applied or worth a note.
    pub(super) fn render_file_filter_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let offered = self.file_filters_offered(cx);
        let active = self.review.file_filter.active.as_ref();
        let note = self.review.file_filter.note.clone();
        if offered.is_empty() && active.is_none() && note.is_none() {
            return None;
        }
        let theme = cx.theme();
        let current = match active {
            Some(active) => format!("{} · from {} (plugin)", active.title, active.provider),
            None => "All files".to_owned(),
        };
        let mut bar = div()
            .id("proofread-file-filter-bar")
            .key_context(crate::FILE_FILTER_KEY_CONTEXT)
            .role(Role::Group)
            .test_support()
            .aria_label("File filter")
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border);
        if !offered.is_empty() || active.is_some() {
            let label = format!(
                "Filter: {}",
                active.map_or_else(|| "All files".to_owned(), |a| filters::short(&a.title, 24))
            );
            let mut controls = h_flex().gap_2().items_center().min_w_0().child(
                Button::new("proofread-file-filter-open")
                    .xsmall()
                    .outline()
                    .label(label)
                    .accessibility_label(format!(
                        "Choose a file filter. Now: {current}. Press Ctrl+Alt+J to choose from the \
                         keyboard"
                    ))
                    .tooltip(format!(
                        "Choose which changed files are listed · now: {current} · Ctrl+Alt+J"
                    ))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_file_filter_picker(window, cx);
                    })),
            );
            if active.is_some() {
                controls = controls.child(
                    Button::new("proofread-file-filter-clear")
                        .xsmall()
                        .ghost()
                        .label("Show all")
                        .accessibility_label("Show all files: remove the file filter")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.choose_file_filter(None, cx);
                        })),
                );
            }
            bar = bar.child(controls);
        }
        if let Some(active) = active {
            let total = self.detail.read(cx).file_entries().len();
            let (text, detail_line) = match &active.keeps {
                Some(keeps) => {
                    let shown = self
                        .detail
                        .read(cx)
                        .file_entries()
                        .iter()
                        .filter(|entry| keeps.contains(entry.id()))
                        .count();
                    (
                        filters::summary(shown, total, &active.title, &active.provider),
                        Some(self.hidden_by_filter(cx).sentence()),
                    )
                }
                None => (
                    format!(
                        "Applying the filter {} (plugin {}); every file is listed until it answers.",
                        active.title, active.provider
                    ),
                    None,
                ),
            };
            let full = match &detail_line {
                Some(line) => format!("{text} · Show all. {line}"),
                None => text.clone(),
            };
            bar = bar.child(
                div()
                    .id("proofread-file-filter-summary")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(full)
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().whitespace_normal().child(text))
                    .when_some(detail_line, |this, line| {
                        this.child(div().whitespace_normal().child(line))
                    }),
            );
        }
        if let Some(note) = note {
            bar = bar.child(
                div()
                    .id("proofread-file-filter-note")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(note.clone())
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(div().whitespace_normal().child(note)),
            );
        }
        Some(bar.into_any_element())
    }
}
