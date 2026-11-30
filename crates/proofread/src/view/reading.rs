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

/// A row of the file list: a directory's heading, or one of its files. Both
/// hold a position among the review's files: the directory's is its first
/// file's.
enum ListRow {
    Directory(usize),
    File(usize),
}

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

    /// Scrolls the file list to the selected file once per change of selection.
    ///
    /// This runs when the list is about to be drawn, not where the selection
    /// changes: the selection moves from keys, clicks, filters and updates, and
    /// the row to show depends on which files the filter lists, which only the
    /// drawn list knows. `files_revealed` remembers what was last shown so a
    /// redraw never fights the reviewer's own scrolling.
    fn reveal_selected_file(&self, selected_row: Option<usize>) {
        if self.files_revealed.get() == selected_row {
            return;
        }
        self.files_revealed.set(selected_row);
        if let Some(row) = selected_row {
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
        // The rows the filters list, as positions among the review's files: the
        // plugin's filter first, then what the reviewer typed in the name
        // filter.
        let typed = self.name_filter.query(cx);
        let query = typed.trim().to_lowercase();
        let listed_by_plugin = {
            let detail = self.detail.read(cx);
            detail
                .file_entries()
                .iter()
                .filter(|entry| detail.lists_file(entry.id()))
                .count()
        };
        let listed: Vec<usize> = {
            let detail = self.detail.read(cx);
            detail
                .file_entries()
                .iter()
                .enumerate()
                .filter(|(_, entry)| detail.lists_file(entry.id()))
                .filter(|(_, entry)| entry.matches_name(&query))
                .map(|(index, _)| index)
                .collect()
        };
        let name_hidden = listed_by_plugin - listed.len();
        // The directory headings and the files under them, in the order the
        // files are read: a heading begins wherever the directory changes.
        let items: Rc<Vec<ListRow>> = Rc::new({
            let detail = self.detail.read(cx);
            let entries = detail.file_entries();
            let mut items = Vec::new();
            let mut directory: Option<&str> = None;
            for index in &listed {
                let entry = &entries[*index];
                if directory != Some(entry.directory()) {
                    directory = Some(entry.directory());
                    items.push(ListRow::Directory(*index));
                }
                items.push(ListRow::File(*index));
            }
            items
        });
        // The row to scroll to is the selected file's, among these items.
        let selected_row = selected.and_then(|index| {
            items
                .iter()
                .position(|row| matches!(row, ListRow::File(at) if *at == index))
        });
        self.reveal_selected_file(selected_row);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new({
            let keyboard = self.history_focus.contains_focused(window, cx);
            let detail = self.detail.read(cx);
            let entries = detail.file_entries();
            items
                .iter()
                .map(|row| match row {
                    ListRow::Directory(_) => size(px(0.), files::group_height(window)),
                    ListRow::File(index) => {
                        let entry = &entries[*index];
                        let state = self.row_state(entry, selected == Some(*index), keyboard, cx);
                        size(
                            px(0.),
                            files::row_height(window, state.note(entry).is_some()),
                        )
                    }
                })
                .collect()
        });
        let mut hint = if self.detail.read(cx).offers_coverage() {
            format!("{FILES_HINT}{}", crate::detail::COVERAGE_KEYS)
        } else {
            FILES_HINT.to_owned()
        };
        if !self.file_filters_offered(cx).is_empty() {
            hint.push_str(" · Ctrl+Alt+J filter the files");
        }
        let entity = cx.entity();
        let list_items = items.clone();
        let list = v_virtual_list(
            entity,
            "proofread-file-list",
            sizes,
            move |this, range, window, cx| {
                let on_select: files::SelectHandler =
                    Rc::new(cx.listener(|this, id: &FileId, _, cx| this.select_file_row(id, cx)));
                let selected = this.detail.read(cx).selected_file_index();
                let keyboard = this.history_focus.contains_focused(window, cx);
                let mut rows = Vec::new();
                for at in range {
                    let Some(row) = list_items.get(at) else {
                        continue;
                    };
                    let detail = this.detail.read(cx);
                    match row {
                        ListRow::Directory(index) => {
                            if let Some(entry) = detail.file_entries().get(*index) {
                                rows.push(files::group_heading(entry.id(), entry.directory(), cx));
                            }
                        }
                        ListRow::File(index) => {
                            if let Some(entry) = detail.file_entries().get(*index) {
                                let state =
                                    this.row_state(entry, selected == Some(*index), keyboard, cx);
                                rows.push(files::file_row(
                                    entry,
                                    state,
                                    on_select.clone(),
                                    window,
                                    cx,
                                ));
                            }
                        }
                    }
                }
                rows
            },
        )
        .track_scroll(&self.files_scroll);
        let narrowed = !query.is_empty();
        let name_summary = narrowed.then(|| {
            let hidden = name_hidden;
            let text = format!(
                "{} of {} files match “{}” · {} hidden by the name",
                listed.len(),
                listed_by_plugin,
                typed.trim(),
                hidden
            );
            div()
                .id("proofread-file-name-filter-summary")
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        });
        div()
            .id("proofread-files-body")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(self.groups_outline(window, cx))
            .child(self.render_file_filter_bar(cx))
            .children(name_summary)
            .child(if listed.is_empty() && narrowed {
                history_message(
                    "proofread-files-name-empty",
                    "No changed file has that in its name. Clear the filter to list them again.",
                    false,
                    false,
                    cx,
                )
            } else if listed.is_empty() {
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
            .children(self.render_coverage_footer(cx))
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

    /// What one file's row says: its findings (and how many the forge has),
    /// its threads, its coverage and whether the last update touched it.
    fn row_state<'a>(
        &'a self,
        entry: &files::FileEntry,
        selected: bool,
        keyboard: bool,
        cx: &'a App,
    ) -> files::RowState<'a> {
        let detail = self.detail.read(cx);
        let sent = detail
            .finding_ids_in_file(entry.id())
            .iter()
            .filter(|id| self.review.findings.standing(id).was_sent())
            .count();
        files::RowState {
            findings: detail.finding_count(entry.id()),
            sent,
            threads: detail.thread_count(entry.path()),
            provider: detail.thread_provider(),
            mark: detail.file_mark(entry.id()),
            updated: detail.changed_in_update(entry.path()),
            selected,
            keyboard,
        }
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
