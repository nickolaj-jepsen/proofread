//! Reading a branch review file by file: the changed-file list as the
//! navigator, and the commands that move between it and the diff.
//!
//! One reader serves a local branch comparison and a pull request: the list is
//! built from whatever comparison the detail region shows, so no source has a
//! layout of its own. Everything here is workspace composition; the retained
//! selection belongs to [`ReviewDetail`](crate::detail::ReviewDetail).

use proofread_review::FileId;

use super::*;

/// The commands of the file list, said once where the list is.
///
/// It wraps rather than truncates: every key a reviewer needs to read a review
/// is on screen at any width. Keys are named as typed (`p`, not `P`).
const FILES_HINT: &str = "In the list: Up/Down choose a file · Enter reads it · Esc back to the list · \
     [ previous file · ] next file · p previous change · n next change · \
     Ctrl+G go to a file by name · Ctrl+Shift+D compare branches";

/// The title of the file list's pane.
const FILES_PANE_TITLE: &str = "Changed files";

impl Proofread {
    /// Whether the changed-file list is the navigator of what is on screen.
    ///
    /// A branch review — two local branches or one pull request — is read as one
    /// change, file by file, so its files take the history pane's place. A
    /// source that lists several reviews to choose from keeps that list: choosing
    /// a review is its own task, and its files stay reachable from the diff's
    /// file picker.
    pub(super) fn files_navigator(&self, cx: &App) -> bool {
        match &self.active {
            Some(ActiveSource::Local) => self.review.branch.is_some(),
            Some(ActiveSource::Forge { provider }) => {
                let host = self.extensions.read(cx);
                if host.forge_selected().as_deref() != Some(provider.as_str()) {
                    return false;
                }
                host.forge_reviews().is_some_and(|reviews| {
                    reviews.reviews().len() == 1
                        && reviews
                            .reviews()
                            .first()
                            .is_some_and(|review| review.comparisons().len() == 1)
                })
            }
            _ => false,
        }
    }

    /// Whether the window is wide enough to keep the file list beside the diff.
    ///
    /// The width the sidebar takes does not count: below this width the list
    /// does not take a column, the diff keeps all the room the sidebar leaves,
    /// and the same files are one command away in the picker.
    pub(super) fn files_pane_fits(&self, window: &Window) -> bool {
        let sidebar = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::px(0.)
        };
        window.viewport_size().width - sidebar
            >= FILES_PANE_MIN_VIEWPORT.to_pixels(window.rem_size()) - gpui_kit::px(1.)
    }

    /// The pane's title: what it lists, and how many.
    pub(super) fn files_pane_title(&self, cx: &App) -> String {
        let detail = self.detail.read(cx);
        match detail.file_entries().len() {
            0 => FILES_PANE_TITLE.to_owned(),
            count if detail.is_filtered() => {
                let shown = detail
                    .file_entries()
                    .iter()
                    .filter(|entry| detail.lists_file(entry.id()))
                    .count();
                format!("{FILES_PANE_TITLE} · {shown} of {count}")
            }
            count => format!("{FILES_PANE_TITLE} · {count}"),
        }
    }

    /// Scrolls the file list to the selected file once per change of selection.
    ///
    /// This runs when the list is about to be drawn, not where the selection
    /// changes: the selection moves from keys, clicks, filters and updates, and
    /// the row to show depends on which files the filter lists, which only the
    /// drawn list knows. `files_revealed` remembers what was last shown so a
    /// redraw never fights the reviewer's own scrolling.
    fn reveal_selected_file(&self, selected: Option<usize>, listed: &[usize]) {
        if self.files_revealed.get() == selected {
            return;
        }
        self.files_revealed.set(selected);
        if let Some(row) = selected.and_then(|index| listed.iter().position(|at| *at == index)) {
            self.files_scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// The file list, or the state that replaces it.
    ///
    /// Waiting, a failure and an answer of no files are each stated here, beside
    /// the list they replace, so none can be mistaken for another.
    pub(super) fn files_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (count, selected, pending, failed) = {
            let detail = self.detail.read(cx);
            (
                detail.file_entries().len(),
                detail.selected_file_index(),
                detail.is_pending(),
                detail.has_failed(),
            )
        };
        if pending {
            return history_message(
                "proofread-files-loading",
                "Reading this comparison…",
                false,
                false,
                cx,
            );
        }
        if failed {
            return history_message(
                "proofread-files-unavailable",
                "There is no file list: this comparison could not be read. The details say why.",
                true,
                false,
                cx,
            );
        }
        if count == 0 {
            return history_message(
                "proofread-files-empty",
                "This comparison has no changed files.",
                false,
                false,
                cx,
            );
        }
        // The rows a filter lists, as positions among the review's files.
        let listed: Rc<Vec<usize>> = Rc::new({
            let detail = self.detail.read(cx);
            detail
                .file_entries()
                .iter()
                .enumerate()
                .filter(|(_, entry)| detail.lists_file(entry.id()))
                .map(|(index, _)| index)
                .collect()
        });
        self.reveal_selected_file(selected, &listed);
        let row_height = files::row_height(window);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(vec![size(px(0.), row_height); listed.len()]);
        let mut hint = if self.detail.read(cx).offers_coverage() {
            format!("{FILES_HINT}{}", crate::detail::COVERAGE_KEYS)
        } else {
            FILES_HINT.to_owned()
        };
        if !self.file_filters_offered(cx).is_empty() {
            hint.push_str(" · Ctrl+Alt+J filter the files");
        }
        let listed_count = listed.len();
        let entity = cx.entity();
        let list = v_virtual_list(
            entity,
            "proofread-file-list",
            sizes,
            move |this, range, window, cx| {
                let listed = listed.clone();
                let on_select: files::SelectHandler =
                    Rc::new(cx.listener(|this, id: &FileId, _, cx| this.select_file_row(id, cx)));
                let detail = this.detail.read(cx);
                let selected = detail.selected_file_index();
                let entries = detail.file_entries();
                let keyboard = this.history_focus.contains_focused(window, cx);
                range
                    .filter_map(|row| listed.get(row).copied())
                    .filter_map(|index| {
                        entries.get(index).map(|entry| {
                            files::file_row(
                                entry,
                                files::RowState {
                                    findings: detail.finding_count(entry.id()),
                                    threads: detail.thread_count(entry.path()),
                                    provider: detail.thread_provider(),
                                    mark: detail.file_mark(entry.id()),
                                    updated: detail.changed_in_update(entry.path()),
                                    selected: selected == Some(index),
                                    keyboard,
                                },
                                on_select.clone(),
                                window,
                                cx,
                            )
                        })
                    })
                    .collect()
            },
        )
        .track_scroll(&self.files_scroll);
        div()
            .id("proofread-files-body")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(self.groups_outline(window, cx))
            .children(self.render_file_filter_bar(cx))
            .child(if listed_count == 0 {
                history_message(
                    "proofread-files-filtered-empty",
                    "The filter keeps none of this review's files. Show all lists them again.",
                    false,
                    false,
                    cx,
                )
            } else {
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(list)
                    .into_any_element()
            })
            // What the last update did, in the column's footer.
            .children(self.render_revision_summary(cx))
            .child(
                // The keys a keyboard-only reviewer needs, where they are looking:
                // nothing here depends on hovering a control to learn them.
                div()
                    .id("proofread-files-hint")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(hint.clone())
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint),
            )
            .into_any_element()
    }

    /// Take the keyboard back to the changed-file list.
    ///
    /// Where the list is not on screen — a narrow window gives its column to
    /// the diff — the same intent is the file picker, which is where the list
    /// lives then.
    pub(super) fn focus_file_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.files_navigator(cx) {
            return;
        }
        if self.files_pane_fits(window) {
            self.history_focus.focus(window, cx);
        } else {
            self.open_file_picker(window, cx);
        }
    }

    /// Open the picker over the comparison's changed files.
    ///
    /// It is the one way to a file by name, whatever the window's width and
    /// whichever source supplied the comparison.
    pub(super) fn open_file_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.read(cx).file_entries().is_empty() {
            return;
        }
        self.open_picker(PickerKind::File, window, cx);
    }

    /// The files the picker offers: each as its row of the list says it. A
    /// filter narrows them, and the filters themselves come first, so the
    /// narrow-width picker offers the same choices as the list's header.
    pub(super) fn file_rows(&self, cx: &App) -> Vec<PickerRow> {
        let detail = self.detail.read(cx);
        let selected = detail.selected_file_index();
        let filtering = self.files_navigator(cx)
            && (!self.file_filters_offered(cx).is_empty()
                || self.review.file_filter.active.is_some());
        let mut rows = if filtering {
            self.filter_rows(cx)
        } else {
            Vec::new()
        };
        rows.extend(
            detail
                .file_entries()
                .iter()
                .enumerate()
                .filter(|(_, entry)| detail.lists_file(entry.id()))
                .map(|(index, entry)| PickerRow {
                    id: format!("proofread-file-choice/{}", entry.id().as_str()),
                    label: entry.label(),
                    selected: selected == Some(index),
                    hint: None,
                    choice: PickerChoice::File {
                        id: entry.id().clone(),
                        search: entry.search_text(),
                    },
                }),
        );
        rows
    }

    /// Show the file the picker chose, and leave the keyboard where the diff is
    /// when no list is beside it.
    pub(super) fn choose_file(&mut self, id: &FileId, window: &mut Window, cx: &mut Context<Self>) {
        self.select_file_row(id, cx);
        if !self.files_navigator(cx) || !self.files_pane_fits(window) {
            self.detail_focus.focus(window, cx);
        }
    }

    /// Select one file from the list and show its diff.
    fn select_file_row(&mut self, id: &FileId, cx: &mut Context<Self>) {
        self.detail.update(cx, |detail, cx| {
            detail.select_file(id, cx);
        });
        cx.notify();
    }
}
