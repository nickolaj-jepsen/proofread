use gpui_kit::{Rems, rems};
use proofread_review::FileId;
use proofread_ui_reader::coverage::FileMark;

const SPLIT_MIN_WIDTH: Rems = rems(2. * crate::DIFF_USEFUL_WIDTH.0);

use super::*;

impl Proofread {
    pub(super) fn reading_a_commit(&self) -> bool {
        self.active == Some(ActiveSource::Local) && self.review.branch.is_none()
    }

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

    pub(super) fn main_area_fits_split(
        &self,
        window: &Window,
        files_navigator: bool,
        finish_open: bool,
    ) -> bool {
        if files_navigator && !self.list_column_fits(window) {
            return false;
        }
        if finish_open && !self.finish_fits(window) {
            return false;
        }
        let sidebar = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::Pixels::ZERO
        };
        let floor = if finish_open {
            crate::DETAIL_MIN_WIDTH
        } else {
            Self::main_area_floor(files_navigator)
        };
        let column = if finish_open && !self.list_column_fits_with_finish(window) {
            gpui_kit::Pixels::ZERO
        } else {
            self.effective_history_width(window, floor)
                .to_pixels(window.rem_size())
        };
        let finish = if finish_open {
            crate::FINISH_INITIAL_WIDTH.to_pixels(window.rem_size())
        } else {
            gpui_kit::Pixels::ZERO
        };
        window.viewport_size().width - sidebar - column - finish
            >= SPLIT_MIN_WIDTH.to_pixels(window.rem_size())
    }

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
        let items: Rc<Vec<files::TreeRow>> = Rc::new({
            let detail = self.detail.read(cx);
            let entries = detail.file_entries();
            files::tree_rows(
                listed.iter().map(|index| (*index, entries[*index].path())),
                &self.closed_folders,
                selected,
            )
        });
        let selected_row = selected.and_then(|index| {
            items.iter().position(
                |row| matches!(row, files::TreeRow::File { index: at, .. } if *at == index),
            )
        });
        self.reveal_selected_file(selected_row);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            items
                .iter()
                .map(|_| size(gpui_kit::Pixels::ZERO, files::row_height(window)))
                .collect(),
        );
        let entity = cx.entity();
        let list_items = items.clone();
        let list = v_virtual_list(
            entity,
            "proofread-file-list",
            sizes,
            move |this, range, window, cx| {
                let on_select: files::SelectHandler =
                    Rc::new(cx.listener(|this, id: &FileId, window, cx| {
                        this.select_file_row(id, window, cx);
                    }));
                let marker = cx.entity();
                let on_mark: Option<files::MarkHandler> =
                    this.review.coverage.is_active().then(|| {
                        Rc::new(
                            move |ids: &[FileId], reviewed: bool, _: &mut Window, cx: &mut App| {
                                marker.update(cx, |this, cx| this.mark_files(ids, reviewed, cx));
                            },
                        ) as files::MarkHandler
                    });
                let on_toggle: files::FolderHandler =
                    Rc::new(cx.listener(|this, path: &str, _, cx| this.toggle_folder(path, cx)));
                let selected = this.detail.read(cx).selected_file_index();
                let keyboard = this.history_focus.contains_focused(window, cx);
                let mut rows = Vec::new();
                for at in range {
                    let Some(row) = list_items.get(at) else {
                        continue;
                    };
                    let detail = this.detail.read(cx);
                    match row {
                        files::TreeRow::Folder {
                            path,
                            name,
                            depth,
                            files: held,
                            open,
                        } => {
                            let ids: Vec<FileId> = held
                                .iter()
                                .filter_map(|index| detail.file_entries().get(*index))
                                .map(|entry| entry.id().clone())
                                .collect();
                            let reviewed = this.review.coverage.is_active().then(|| {
                                ids.iter()
                                    .filter(|id| {
                                        matches!(
                                            detail.file_mark(id),
                                            Some(FileMark::Reviewed { .. })
                                        )
                                    })
                                    .count()
                            });
                            rows.push(files::folder_row(
                                path,
                                name,
                                *depth,
                                *open,
                                files::FolderState {
                                    reviewed,
                                    holds_selection: selected
                                        .is_some_and(|selected| held.contains(&selected)),
                                    on_toggle: on_toggle.clone(),
                                    on_mark: on_mark.clone(),
                                    ids,
                                },
                                window,
                                cx,
                            ));
                        }
                        files::TreeRow::File { index, depth } => {
                            if let Some(entry) = detail.file_entries().get(*index) {
                                let mut state =
                                    this.row_state(entry, selected == Some(*index), keyboard, cx);
                                state.depth = *depth;
                                state.on_mark = on_mark.clone();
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
                .px(proofread_theme::INSET)
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_size(proofread_theme::SMALL)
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
            .children(self.groups_outline(cx))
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
            .into_any_element()
    }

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
            depth: 0,
            on_mark: None,
        }
    }

    fn toggle_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.closed_folders.remove(path) {
            self.closed_folders.insert(path.to_owned());
        }
        cx.notify();
    }

    pub(super) fn focus_file_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lists_commit_files(cx) || (self.lists_uses(cx) && !self.files_navigator(cx)) {
            self.history_focus.focus(window, cx);
            return;
        }
        if !self.files_navigator(cx) {
            return;
        }
        if self.list_column_fits(window) {
            self.history_focus.focus(window, cx);
        } else {
            self.open_file_picker(window, cx);
        }
    }

    pub(super) fn open_file_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.read(cx).file_entries().is_empty() {
            return;
        }
        self.open_picker(PickerKind::File, window, cx);
    }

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
                    group: None,
                    badge: None,
                    choice: PickerChoice::File {
                        id: entry.id().clone(),
                        search: entry.search_text(),
                    },
                }),
        );
        rows
    }

    pub(super) fn choose_file(&mut self, id: &FileId, window: &mut Window, cx: &mut Context<Self>) {
        self.select_file_row(id, window, cx);
        self.close_narrow_list(window, cx);
        if !self.files_navigator(cx) || !self.list_column_fits(window) {
            self.detail_focus.focus(window, cx);
        }
    }

    fn select_file_row(&mut self, id: &FileId, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_page(window, cx);
        self.detail.update(cx, |detail, cx| {
            detail.select_file(id, cx);
        });
        cx.notify();
    }
}
