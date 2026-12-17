//! The Findings tab of the list column: every finding of the review's draft, in
//! the order they are read, and the way to each.
//!
//! The rows are whole-change findings first, then the findings of each file in
//! the order the files are read (the file's own first, then its lines), and
//! last the findings whose file has left the review. A finding still being
//! written has a row of its own; after Esc the row offers to resume the draft.
//! Choosing a row scrolls the diff to the finding's card and marks the row;
//! `f` does the same for the next one.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gpui_kit::component::Icon;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::{FocusHandle, ScrollHandle};
use proofread_review::{ComposerPlace, Finding, FindingId, FindingTarget, Shown};

use super::*;
use crate::findings;
use proofread_ui_findings::finding_card;
use proofread_ui_findings::finding_card::Stand;
use proofread_ui_findings::words as finding_words;

/// What the Findings tab keeps for the review on screen: which finding is
/// chosen, and what the list needs to follow the keyboard.
#[derive(Default)]
pub(super) struct FindingsTabState {
    /// The finding the diff was last taken to, which the tab marks and `f`
    /// steps on from. Not saved: a new window starts with none.
    pub(super) chosen: Option<FindingId>,
    /// A finding the list must scroll to the next time it is drawn.
    reveal: RefCell<Option<FindingId>>,
    /// The list's scroll, so a chosen row can be brought into view.
    scroll: ScrollHandle,
    /// The keyboard handle of each row, by the row's key.
    focus: RefCell<BTreeMap<String, FocusHandle>>,
}

impl FindingsTabState {
    /// Ask for the list to bring a finding's row into view.
    pub(super) fn reveal(&self, id: &FindingId) {
        *self.reveal.borrow_mut() = Some(id.clone());
    }

    fn handle(&self, key: &str, cx: &mut Context<Proofread>) -> FocusHandle {
        self.focus
            .borrow_mut()
            .entry(key.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

/// Which part of the review a row is on, in the order the tab lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    /// The whole change.
    Change,
    /// A file of the review.
    File,
    /// A file that left the review.
    Left,
}

/// Whether a row is on a file itself or on a line of it, the file first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    File,
    Line,
}

/// Where a row sits among the others.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Order {
    group: Group,
    /// The file's position among the files read.
    file: usize,
    kind: Kind,
    line: usize,
    /// Saved findings in the order of the draft, then what is being written.
    seq: usize,
}

/// What a row is.
#[allow(clippy::large_enum_variant)]
enum RowKind {
    Saved(Finding),
    Writing(ComposerPlace),
}

struct Row {
    order: Order,
    kind: RowKind,
}

impl Row {
    fn key(&self) -> String {
        match &self.kind {
            RowKind::Saved(finding) => finding.id().as_str().to_owned(),
            RowKind::Writing(place) => match place {
                ComposerPlace::Change => "change".to_owned(),
                ComposerPlace::File { path } => format!("file:{path}"),
                ComposerPlace::Line { path, side, line } => {
                    format!("line:{path}:{}:{line}", finding_words::side_word(*side))
                }
                ComposerPlace::Finding(id) => id.as_str().to_owned(),
            },
        }
    }
}

/// The place a row names: what stands first, and a word beside it.
struct Place {
    name: String,
    tag: Option<&'static str>,
}

fn place_of(finding: &Finding) -> Place {
    match finding.shown() {
        Shown::Comparison => Place {
            name: "Whole change".to_owned(),
            tag: None,
        },
        Shown::File(file) => Place {
            name: file.path().to_owned(),
            tag: Some("file"),
        },
        Shown::Line(file, line) => Place {
            name: format!("{}:{}", file.path(), line.line()),
            tag: None,
        },
        Shown::Unmatched(_) => match finding.target() {
            FindingTarget::Line(file, line) => Place {
                name: format!("{}:{}", file.path(), line.line()),
                tag: Some("not found in the updated review"),
            },
            FindingTarget::File(file) => Place {
                name: file.path().to_owned(),
                tag: Some("no longer in this review"),
            },
            _ => Place {
                name: "Whole change".to_owned(),
                tag: None,
            },
        },
    }
}

fn writing_place(place: &ComposerPlace) -> Place {
    match place {
        ComposerPlace::Change | ComposerPlace::Finding(_) => Place {
            name: "Whole change".to_owned(),
            tag: None,
        },
        ComposerPlace::File { path } => Place {
            name: path.clone(),
            tag: Some("file"),
        },
        ComposerPlace::Line { path, line, .. } => Place {
            name: format!("{path}:{line}"),
            tag: None,
        },
    }
}

impl Proofread {
    /// The rows of the tab, in the order they are read.
    fn finding_rows(&self, cx: &App) -> Vec<Row> {
        let Some(draft) = self.review.findings.draft() else {
            return Vec::new();
        };
        let detail = self.detail.read(cx);
        let position = |path: &str| {
            detail
                .file_entries()
                .iter()
                .position(|entry| entry.path() == path)
        };
        let order_of_path = |path: &str, line: Option<usize>, seq: usize| match position(path) {
            Some(file) => Order {
                group: Group::File,
                file,
                kind: if line.is_some() {
                    Kind::Line
                } else {
                    Kind::File
                },
                line: line.unwrap_or(0),
                seq,
            },
            None => Order {
                group: Group::Left,
                file: 0,
                kind: Kind::File,
                line: line.unwrap_or(0),
                seq,
            },
        };
        let mut rows: Vec<Row> = draft
            .findings()
            .iter()
            .enumerate()
            .map(|(seq, finding)| {
                let order = match finding.shown() {
                    Shown::Comparison => Order {
                        group: Group::Change,
                        file: 0,
                        kind: Kind::File,
                        line: 0,
                        seq,
                    },
                    Shown::File(file) => order_of_path(file.path(), None, seq),
                    Shown::Line(file, line) => order_of_path(file.path(), Some(line.line()), seq),
                    Shown::Unmatched(Some(file)) => order_of_path(file.path(), None, seq),
                    Shown::Unmatched(None) => match finding.target() {
                        FindingTarget::Line(_, line) => Order {
                            group: Group::Left,
                            file: 0,
                            kind: Kind::File,
                            line: line.line(),
                            seq,
                        },
                        FindingTarget::File(_) => Order {
                            group: Group::Left,
                            file: 0,
                            kind: Kind::File,
                            line: 0,
                            seq,
                        },
                        _ => Order {
                            group: Group::Change,
                            file: 0,
                            kind: Kind::File,
                            line: 0,
                            seq,
                        },
                    },
                };
                Row {
                    order,
                    kind: RowKind::Saved(finding.clone()),
                }
            })
            .collect();
        // What is being written: the open composer's place, and every place that
        // kept words. Edited words of a saved finding stay with its own row.
        let mut writing = self.review.findings.unsaved_places();
        if let Some(open) = self.composer_place()
            && !writing.contains(&open)
        {
            writing.push(open);
        }
        let base = rows.len();
        for (at, place) in writing
            .into_iter()
            .filter(|place| !matches!(place, ComposerPlace::Finding(_)))
            .enumerate()
        {
            let seq = base + at;
            let order = match &place {
                ComposerPlace::Change => Order {
                    group: Group::Change,
                    file: 0,
                    kind: Kind::File,
                    line: 0,
                    seq,
                },
                ComposerPlace::File { path } => order_of_path(path, None, seq),
                ComposerPlace::Line { path, line, .. } => order_of_path(path, Some(*line), seq),
                ComposerPlace::Finding(_) => continue,
            };
            rows.push(Row {
                order,
                kind: RowKind::Writing(place),
            });
        }
        rows.sort_by(|a, b| a.order.cmp(&b.order));
        rows
    }

    /// The saved findings in the order the tab lists them, by identity.
    fn finding_order(&self, cx: &App) -> Vec<FindingId> {
        self.finding_rows(cx)
            .into_iter()
            .filter_map(|row| match row.kind {
                RowKind::Saved(finding) => Some(finding.id().clone()),
                RowKind::Writing(_) => None,
            })
            .collect()
    }

    /// Take the diff to a finding and mark it in the tab.
    pub(super) fn choose_finding(
        &mut self,
        id: &FindingId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(id))
            .cloned()
        else {
            return false;
        };
        self.review.column.findings.chosen = Some(id.clone());
        self.review.column.findings.reveal(id);
        let shown = self
            .detail
            .update(cx, |detail, cx| detail.reveal_finding(&finding, cx));
        // A finding outside the scope is still the review's: all changes are
        // shown, and it is revealed there once they are read (D7).
        if !shown
            && self
                .review
                .branch
                .as_ref()
                .is_some_and(crate::branch::BranchReview::scoped)
        {
            self.review.reveal_after_read = Some(id.clone());
            self.review.findings.clear_notice();
            self.set_review_scope(false, cx);
            return true;
        }
        if shown {
            self.review.findings.clear_notice();
        } else {
            self.review.findings.say(
                "That finding's file is no longer in this review, so there is nothing to scroll \
                 to. The Findings tab keeps it: place it on a line, keep it as it is, or remove \
                 it.",
            );
        }
        cx.notify();
        shown
    }

    /// Reveal the finding chosen outside the scope, now that all changes are
    /// read.
    pub(super) fn reveal_after_read(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.review.reveal_after_read.take() else {
            return;
        };
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(&id))
            .cloned()
        else {
            return;
        };
        self.review.column.findings.reveal(&id);
        self.detail
            .update(cx, |detail, cx| detail.reveal_finding(&finding, cx));
    }

    /// `f`: the next finding after the chosen one, in the order the tab lists
    /// them. With none chosen it is the first; after the last it wraps to the
    /// first and says so in a notice above the diff.
    ///
    /// On a commit, which has no draft, it does nothing.
    pub(super) fn step_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if self.review.findings.draft().is_none() {
            if !self.reading_a_commit() {
                self.review.findings.say(
                    "Findings are written in a branch review or a pull request. Open one first.",
                );
                cx.notify();
            }
            return;
        }
        let order = self.finding_order(cx);
        if order.is_empty() {
            self.review.findings.say(
                "There are no findings yet. c writes one on the selected line, Shift+C on the \
                 file.",
            );
            cx.notify();
            return;
        }
        let at = self
            .review
            .column
            .findings
            .chosen
            .as_ref()
            .and_then(|chosen| order.iter().position(|id| id == chosen));
        let (next, wrapped) = match at {
            Some(at) if at + 1 < order.len() => (at + 1, false),
            Some(_) => (0, true),
            None => (0, false),
        };
        self.choose_finding(&order[next], window, cx);
        if wrapped {
            self.review.findings.say(
                "That was the last finding. This is the first one again: f goes on from here.",
            );
            cx.notify();
        }
    }

    /// Focus the active composer or resume the draft chosen in the list.
    fn continue_writing(
        &mut self,
        place: &ComposerPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.composer_place() {
            if &open == place || !self.composer_words_are_kept(cx) {
                self.focus_composer(window, cx);
                return;
            }
            // The words could not be kept: the editor stays open with them, so
            // choosing another place must not replace what is in it.
            if self.close_composer(window, cx).is_err() {
                return;
            }
        }
        match place {
            ComposerPlace::Change | ComposerPlace::Finding(_) => {
                self.write_on_comparison(window, cx)
            }
            ComposerPlace::File { path } => {
                let Some(file) = self.detail.read(cx).file_at_path(path) else {
                    self.review
                        .findings
                        .say("This draft’s file is not in the current comparison.");
                    cx.notify();
                    return;
                };
                self.detail
                    .update(cx, |detail, cx| detail.select_file(&file, cx));
                self.write_on_file(window, cx);
            }
            ComposerPlace::Line { path, side, line } => self.write_on_line(
                Some(proofread_ui_reader::pick::LinePick {
                    path: path.clone(),
                    side: *side,
                    line: *line,
                }),
                window,
                cx,
            ),
        }
    }

    /// The Findings tab.
    pub(super) fn findings_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.review.findings.draft().is_none() {
            return Self::column_note(
                "proofread-findings-none",
                "Findings are written in a branch review or a pull request.".to_owned(),
                cx,
            );
        }
        let rows = self.finding_rows(cx);
        let stands = self.review.findings.stands(self.reviewing_uncommitted());
        let state = &self.review.column.findings;
        // A finding chosen by `f` is scrolled to once the rows are laid out.
        let reveal = state.reveal.borrow_mut().take();
        if let Some(id) = reveal
            && let Some(at) = rows
                .iter()
                .position(|row| matches!(&row.kind, RowKind::Saved(finding) if finding.id() == &id))
        {
            state.scroll.scroll_to_item(at);
        }
        let mut list = div()
            .id("proofread-findings-list")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&state.scroll);
        if rows.is_empty() {
            list = list.child(
                div()
                    .id("proofread-findings-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(EMPTY)
                    .px_3()
                    .py_2()
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child(EMPTY),
            );
        }
        for row in &rows {
            list = list.child(self.finding_row(row, &stands, window, cx));
        }
        div()
            .id("proofread-findings-tab")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.findings_head(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .vertical_scrollbar(&state.scroll),
            )
            .child(self.findings_foot(&stands, cx))
            .into_any_element()
    }

    /// The saved findings of a review that cannot be reopened, listed where its
    /// alert is, so they can be read without the diff.
    pub(super) fn findings_without_the_diff(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = self.finding_rows(cx);
        if rows.is_empty() {
            return None;
        }
        let stands = self.review.findings.stands(self.reviewing_uncommitted());
        let mut list = div()
            .id("proofread-resume-findings")
            .role(Role::Group)
            .test_support()
            .aria_label(findings_count(rows.len()))
            .flex()
            .flex_col()
            .max_h(rems(16.))
            .overflow_y_scroll()
            .text_color(cx.theme().foreground);
        for row in &rows {
            list = list.child(self.finding_row(row, &stands, window, cx));
        }
        Some(list.into_any_element())
    }

    /// The head of the tab: the "Finding" menu, with the three places a finding
    /// can be about.
    fn findings_head(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("proofread-findings-menu")
                    .small()
                    .outline()
                    .flex_shrink_0()
                    .icon(Icon::new(IconName::Plus))
                    .dropdown_caret(true)
                    .label("Finding")
                    .accessibility_label("Write a finding")
                    .tooltip(
                        "Write a finding on the selected line (c), the file (Shift+C) or the \
                         whole change",
                    )
                    .dropdown_menu(move |menu, _, _| {
                        [
                            ("On the selected line…", 0),
                            ("On the file…", 1),
                            ("On the whole change…", 2),
                        ]
                        .into_iter()
                        .fold(menu, |menu, (label, which)| {
                            let view = view.clone();
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| match which {
                                    0 => this.write_on_line(None, window, cx),
                                    1 => this.write_on_file(window, cx),
                                    _ => this.write_on_comparison(window, cx),
                                });
                            }))
                        })
                    }),
            )
            .into_any_element()
    }

    /// The foot of the tab: how the draft stands, and the key that steps on.
    fn findings_foot(&self, stands: &finding_card::Stands, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (mut not_sent, mut sent, mut unconfirmed) = (0, 0, 0);
        for stand in stands.values() {
            if stand.link.is_some() {
                sent += 1;
            } else if stand.words == "Not confirmed" {
                unconfirmed += 1;
            } else {
                not_sent += 1;
            }
        }
        let mut parts = Vec::new();
        if not_sent > 0 {
            parts.push(format!("{not_sent} not sent"));
        }
        if sent > 0 {
            let provider = stands
                .values()
                .find_map(|stand| stand.provider.clone())
                .unwrap_or_else(|| "the forge".to_owned());
            parts.push(format!("{sent} on {provider}"));
        }
        if unconfirmed > 0 {
            parts.push(format!("{unconfirmed} not confirmed"));
        }
        let summary = parts.join(" · ");
        div()
            .id("proofread-findings-foot")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("proofread-findings-summary")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(summary.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(summary),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(proofread_keys::key_cap(&crate::ShowNextFinding, cx))
                    .child("next finding"),
            )
            .into_any_element()
    }

    /// One row of the tab.
    fn finding_row(
        &self,
        row: &Row,
        stands: &finding_card::Stands,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = row.key();
        let focus = self.review.column.findings.handle(&key, cx);
        let theme = cx.theme();
        let (place, status, words, whose, label, chosen, unmatched, id) = match &row.kind {
            RowKind::Saved(finding) => {
                let id = finding.id().clone();
                let place = place_of(finding);
                let stand: Stand = stands.get(&id).cloned().unwrap_or_else(|| Stand {
                    words: "Not sent".to_owned(),
                    ..Stand::default()
                });
                let editing = matches!(
                    self.composer_place(),
                    Some(ComposerPlace::Finding(open)) if open == id
                );
                let status = if editing {
                    "Writing now".to_owned()
                } else {
                    stand.words.clone()
                };
                let mut label = format!("{}. {status}", finding_card::name(finding));
                if let Some(link) = &stand.link {
                    label.push_str(&format!(" ({link})"));
                }
                for note in &stand.notes {
                    label.push_str(&format!(". {note}"));
                }
                if let Some(note) = finding_words::edited_note(finding) {
                    label.push_str(&format!(". {note}"));
                }
                let chosen = self.review.column.findings.chosen.as_ref() == Some(&id);
                let unmatched = finding.is_unmatched();
                // What it was written against, and what an update did to it.
                label.push_str(&format!(
                    ". {}",
                    findings::written_against(finding, self.reviewing_uncommitted())
                ));
                if let Some(note) = finding_words::update_note(finding) {
                    label.push_str(&format!(". {note}"));
                }
                (
                    place,
                    status,
                    finding.text().to_owned(),
                    finding.origin().map(|_| finding_card::whose(finding)),
                    label,
                    chosen,
                    unmatched.then(|| finding.clone()),
                    Some(id),
                )
            }
            RowKind::Writing(place) => {
                let named = writing_place(place);
                let active = self.composer_place().as_ref() == Some(place);
                let status = if active {
                    "Writing now"
                } else {
                    "Unfinished draft · Resume"
                };
                let preview = self
                    .review
                    .findings
                    .unsaved(place)
                    .and_then(|words| words.trim().lines().next())
                    .unwrap_or("Not saved as a finding yet");
                let label = format!("{status}, on {}. {preview}", named.name);
                (
                    named,
                    status.to_owned(),
                    preview.to_owned(),
                    None,
                    label,
                    false,
                    None,
                    None,
                )
            }
        };
        let writing_place_value = match &row.kind {
            RowKind::Writing(place) => Some(place.clone()),
            RowKind::Saved(_) => None,
        };
        let row_id = match &id {
            Some(id) => format!("proofread-finding-row/{}", id.as_str()),
            None => format!("proofread-finding-writing/{key}"),
        };
        let go = {
            let id = id.clone();
            // The draft this row was drawn for. A click can reach the row after
            // the tab has been given another review's draft, whose finding may
            // have the same name (`finding-1`): then the row is not about it.
            let owner = self.review.findings.key().cloned();
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if !this.owns_draft(owner.as_ref()) {
                    return;
                }
                if let Some(id) = &id {
                    // In a narrow window the list is over the diff: choosing a
                    // finding that has a place closes it on that place.
                    if this.choose_finding(id, window, cx) {
                        this.close_narrow_list(window, cx);
                    }
                } else if let Some(place) = &writing_place_value {
                    this.close_narrow_list(window, cx);
                    this.continue_writing(place, window, cx);
                }
            })
        };
        let muted = theme.muted_foreground;
        let clickable = div()
            .id(gpui_kit::ElementId::Name(row_id.into()))
            .role(Role::ListItem)
            .test_support()
            .aria_label(label)
            .aria_selected(chosen)
            .track_focus(&focus)
            .tab_stop(true)
            // The outline is always reserved, so the row does not move when it
            // takes the keyboard; it shows for keyboard focus only.
            .border_2()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|style| style.border_color(theme.ring))
            .flex()
            .flex_col()
            .gap_0p5()
            .px_3()
            .py_1()
            .text_size(proofread_theme::SMALL)
            .hover(|style| style.bg(theme.list_hover))
            .on_click(go)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().min_w_0().truncate().font_semibold().child(place.name))
                            .children(
                                place
                                    .tag
                                    .map(|tag| div().flex_shrink_0().text_color(muted).child(tag)),
                            ),
                    )
                    .child(div().flex_shrink_0().text_color(muted).child(status)),
            )
            .child(
                div()
                    .min_w_0()
                    .w_full()
                    .line_clamp(3)
                    .whitespace_normal()
                    .child(words),
            )
            .children(whose.map(|whose| div().text_color(muted).child(whose)));
        let mut item = div()
            .id(gpui_kit::ElementId::Name(
                format!("proofread-finding-item/{key}").into(),
            ))
            .relative()
            .flex_shrink_0()
            .border_b_1()
            .border_color(theme.border)
            .when(chosen, |this| this.bg(theme.list_active))
            .child(clickable);
        if let Some(finding) = unmatched {
            item = item.child(self.unmatched_ways_out(&finding, cx));
        }
        item.into_any_element()
    }

    /// What was written on, and the three ways out of an unmatched finding.
    fn unmatched_ways_out(&self, finding: &Finding, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = finding.id().clone();
        // The draft these controls were drawn for: see the row's own listener.
        let owner = self.review.findings.key().cloned();
        let can_place = matches!(finding.target(), FindingTarget::Line(..));
        let can_keep = !finding.is_kept_unmatched();
        let mut notes = vec![findings::written_against(
            finding,
            self.reviewing_uncommitted(),
        )];
        notes.extend(finding_words::update_note(finding));
        let button = |kind: &str| {
            gpui_kit::ElementId::Name(format!("proofread-findings-{kind}/{}", id.as_str()).into())
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .pb_1()
            .text_size(proofread_theme::SMALL)
            .children(notes.into_iter().enumerate().map(|(at, note)| {
                div()
                    .id(gpui_kit::ElementId::Name(
                        format!("proofread-findings-note{at}/{}", id.as_str()).into(),
                    ))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(note.clone())
                    .text_color(theme.muted_foreground)
                    .whitespace_normal()
                    .child(note)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(can_keep, |this| {
                        let id = id.clone();
                        let owner = owner.clone();
                        this.child(
                            Button::new(button("keep"))
                                .small()
                                .outline()
                                .label("Keep as it is")
                                .accessibility_label(
                                    "Keep the unmatched finding as it is, from the Findings tab",
                                )
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if this.owns_draft(owner.as_ref()) {
                                        this.keep_unmatched(&id, cx)
                                    }
                                })),
                        )
                    })
                    .when(can_place && can_keep, |this| {
                        let id = id.clone();
                        let owner = owner.clone();
                        this.child(
                            Button::new(button("place"))
                                .small()
                                .outline()
                                .label("Place on selected line")
                                .accessibility_label(
                                    "Place the unmatched finding on the line selected in the \
                                     diff, from the Findings tab",
                                )
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if this.owns_draft(owner.as_ref()) {
                                        this.place_unmatched(&id, cx)
                                    }
                                })),
                        )
                    })
                    .child({
                        let id = id.clone();
                        let owner = owner.clone();
                        Button::new(button("remove"))
                            .small()
                            .outline()
                            .label("Remove")
                            .accessibility_label(
                                "Remove the unmatched finding, from the Findings tab",
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if this.owns_draft(owner.as_ref()) {
                                    this.remove_finding(&id, cx)
                                }
                            }))
                    }),
            )
            .into_any_element()
    }
}

fn findings_count(count: usize) -> String {
    match count {
        1 => "1 finding saved on this device".to_owned(),
        count => format!("{count} findings saved on this device"),
    }
}

/// What an empty draft says, and how to write the first finding.
const EMPTY: &str = "No findings yet. Write one on the selected line with c, on the file with \
                     Shift+C, or use the Finding menu above.";
