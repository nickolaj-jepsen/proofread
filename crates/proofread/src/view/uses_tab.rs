//! The list of where a name is used, on the lists' strip for as long as it is
//! asked for.

use std::cell::Cell;
use std::collections::BTreeSet;

use gpui_kit::component::Icon;
use gpui_kit::component::tooltip::Tooltip;
use proofread_comparison::Side;
use proofread_language::Found;
use proofread_ui_reader::files::row_height;
use proofread_ui_repositories::history::marked;

use super::code::{Asked, Failed, Work};
use super::code_places::Place;
use super::column::ColumnTab;
use super::settings_code::CODE_NAVIGATION;
use super::*;
use crate::uses::{self, Group, InReview, Row, Use};
use crate::{
    CloseUsesGroup, FirstUse, LastUse, LeaveUses, NextUse, OpenUse, OpenUsesGroup, PreviousUse,
};

pub(super) struct Uses {
    asked: Asked,
    _work: Work,
    state: State,
    defined: Option<Found>,
    tab_before: ColumnTab,
    /// It is what the history's column shows.
    in_front: bool,
    closed: BTreeSet<Group>,
    chosen: Option<Chosen>,
    /// A row to scroll to when the list is drawn next.
    reveal: Cell<bool>,
    scroll: VirtualListScrollHandle,
    defined_focus: FocusHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    Group(Group),
    Use(usize),
}

enum State {
    Working(String),
    Failed(Failed),
    Found {
        uses: Rc<Vec<Use>>,
        left_out: usize,
        notes: Vec<String>,
    },
}

impl Uses {
    pub(super) fn asked(&self) -> &Asked {
        &self.asked
    }

    pub(super) fn lacks_a_server(&self) -> bool {
        matches!(self.state, State::Failed(Failed { settings: true, .. }))
    }

    fn found(&self) -> Option<&Rc<Vec<Use>>> {
        match &self.state {
            State::Found { uses, .. } => Some(uses),
            _ => None,
        }
    }

    fn rows(&self) -> Vec<Row> {
        self.found()
            .map(|uses| uses::rows(uses, &self.closed))
            .unwrap_or_default()
    }

    fn choose(&mut self, chosen: Option<Chosen>) {
        self.chosen = chosen;
        self.reveal.set(true);
    }
}

fn choice(row: &Row) -> Option<Chosen> {
    match row {
        Row::Group { group, .. } => Some(Chosen::Group(*group)),
        Row::Use(at) => Some(Chosen::Use(*at)),
        Row::File { .. } => None,
    }
}

impl Proofread {
    pub(super) fn open_uses(
        &mut self,
        asked: Asked,
        work: Work,
        defined: Option<Found>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words = format!("Looking up {}…", asked.pick.name);
        let tab_before = self.lasting_tab();
        self.code.uses = Some(Uses {
            asked,
            _work: work,
            state: State::Working(words),
            defined,
            tab_before,
            in_front: true,
            closed: BTreeSet::new(),
            chosen: None,
            reveal: Cell::new(false),
            scroll: VirtualListScrollHandle::new(),
            defined_focus: cx.focus_handle().tab_stop(true),
        });
        self.show_uses(window, cx);
    }

    /// Asks the same with something else set, and moves nothing on screen.
    pub(super) fn uses_begun_again(
        &mut self,
        asked: Asked,
        work: Work,
        words: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(uses) = &mut self.code.uses {
            uses.asked = asked;
            uses._work = work;
        }
        self.uses_working(words, cx);
    }

    pub(super) fn show_uses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files_navigator(cx) {
            // There is no room for the list beside it.
            if self.finish_is_open(cx) && !self.list_column_fits_with_finish(window) {
                self.close_submission(window, cx);
            }
            self.show_list(ColumnTab::Uses, window, cx);
        } else {
            self.show_history_uses(true, cx);
            self.history_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn show_history_uses(&mut self, in_front: bool, cx: &mut Context<Self>) {
        if let Some(uses) = &mut self.code.uses {
            uses.in_front = in_front;
            cx.notify();
        }
    }

    /// Whether the list column shows the uses.
    pub(super) fn lists_uses(&self, cx: &App) -> bool {
        let Some(uses) = &self.code.uses else {
            return false;
        };
        if self.files_navigator(cx) {
            self.review.column.tab == ColumnTab::Uses
        } else {
            uses.in_front && self.active.is_some()
        }
    }

    pub(super) fn uses_count(&self) -> Option<usize> {
        match &self.code.uses.as_ref()?.state {
            State::Found { uses, left_out, .. } => Some(uses.len() + left_out),
            _ => None,
        }
    }

    /// The tab that the review is saved with: the uses are asked for anew.
    pub(super) fn lasting_tab(&self) -> ColumnTab {
        match (self.review.column.tab, &self.code.uses) {
            (ColumnTab::Uses, Some(uses)) => uses.tab_before,
            (ColumnTab::Uses, None) => ColumnTab::Files,
            (tab, _) => tab,
        }
    }

    pub(super) fn close_uses(&mut self, cx: &mut Context<Self>) {
        let tab = self.lasting_tab();
        if self.code.uses.take().is_some() {
            // It is the tab that was saved all along.
            self.review.column.tab = tab;
            cx.notify();
        }
    }

    pub(super) fn uses_working(&mut self, words: String, cx: &mut Context<Self>) {
        self.set_uses_state(State::Working(words), cx);
    }

    pub(super) fn uses_failed(&mut self, failed: Failed, cx: &mut Context<Self>) {
        self.set_uses_state(State::Failed(failed), cx);
    }

    pub(super) fn uses_found(
        &mut self,
        found: Vec<Found>,
        left_out: usize,
        notes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(side) = self.code.uses.as_ref().map(|uses| uses.asked.side()) else {
            return;
        };
        let uses = uses::in_order(
            found,
            |path| self.shown_path(path),
            |found| self.standing_of(found, side, cx),
        );
        let state = State::Found {
            uses: Rc::new(uses),
            left_out,
            notes,
        };
        self.set_uses_state(state, cx);
        if let Some(uses) = &mut self.code.uses {
            let first = uses.rows().iter().find_map(|row| match row {
                Row::Use(at) => Some(Chosen::Use(*at)),
                _ => None,
            });
            uses.choose(first);
        }
    }

    fn standing_of(&self, found: &Found, side: Side, cx: &App) -> InReview {
        let proofread_language::Source::Tree(path) = &found.source else {
            return InReview::default();
        };
        let Some(name) = self.changed_file(side, path, cx) else {
            return InReview::default();
        };
        let detail = self.detail.read(cx);
        let mut files = detail.file_entries().iter();
        InReview {
            file: Some(
                files
                    .position(|entry| entry.path() == name)
                    .unwrap_or(usize::MAX - 1),
            ),
            is_changed: detail.changes_line(&name, side, found.line),
        }
    }

    fn set_uses_state(&mut self, state: State, cx: &mut Context<Self>) {
        if let Some(uses) = &mut self.code.uses {
            uses.state = state;
            cx.notify();
        }
    }

    pub(super) fn take_defined(
        &mut self,
        found: &[proofread_language::Definition],
        cx: &mut Context<Self>,
    ) {
        if let (Some(uses), [only]) = (&mut self.code.uses, found) {
            uses.defined = Some(only.found.clone());
            cx.notify();
        }
    }

    fn step_use(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(uses) = &mut self.code.uses else {
            return;
        };
        let choices: Vec<Chosen> = uses.rows().iter().filter_map(choice).collect();
        let at = choices.iter().position(|it| Some(*it) == uses.chosen);
        let next = match at {
            Some(at) => at.saturating_add_signed(delta),
            None => 0,
        };
        if let Some(chosen) = choices.get(next.min(choices.len().saturating_sub(1))) {
            uses.choose(Some(*chosen));
            cx.notify();
        }
    }

    fn fold_uses(&mut self, group: Group, open: bool, cx: &mut Context<Self>) {
        let Some(uses) = &mut self.code.uses else {
            return;
        };
        if open {
            uses.closed.remove(&group);
        } else {
            uses.closed.insert(group);
        }
        uses.choose(Some(Chosen::Group(group)));
        cx.notify();
    }

    fn fold_chosen_group(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(uses) = &self.code.uses else {
            return;
        };
        let group = match uses.chosen {
            Some(Chosen::Group(group)) => Some(group),
            // Opening is of no use to a row that is in an open group.
            Some(Chosen::Use(at)) if !open => {
                uses.found().and_then(|uses| Some(uses.get(at)?.group))
            }
            _ => None,
        };
        if let Some(group) = group {
            self.fold_uses(group, open, cx);
        }
    }

    fn open_chosen_use(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uses) = &self.code.uses else {
            return;
        };
        match uses.chosen {
            Some(Chosen::Use(at)) => self.open_use(at, window, cx),
            Some(Chosen::Group(group)) => {
                let is_closed = uses.closed.contains(&group);
                self.fold_uses(group, is_closed, cx);
            }
            None => {}
        }
    }

    fn open_use(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uses) = &mut self.code.uses else {
            return;
        };
        let Some(used) = uses.found().and_then(|uses| uses.get(at)).cloned() else {
            return;
        };
        uses.choose(Some(Chosen::Use(at)));
        let side = uses.asked.side();
        let place = self.place_of(&used.found, side, cx);
        self.go_to(place, window, cx);
        cx.notify();
    }

    fn open_defined(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place: Option<Place> = self.code.uses.as_ref().and_then(|uses| {
            let defined = uses.defined.as_ref()?;
            Some(self.place_of(defined, uses.asked.side(), cx))
        });
        if let Some(place) = place {
            self.go_to(place, window, cx);
        }
    }

    pub(super) fn uses_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(uses) = &self.code.uses else {
            return div().into_any_element();
        };
        let body = match &uses.state {
            State::Working(words) => {
                super::loading::busy_line("proofread-uses-working", words.clone(), cx)
                    .px(proofread_theme::INSET)
                    .py_2()
                    .into_any_element()
            }
            State::Failed(failed) => uses_failure(failed, cx),
            State::Found { uses: found, .. } if found.is_empty() => Self::column_note(
                "proofread-uses-none",
                format!("No uses of {} found.", uses.asked.pick.name),
                cx,
            ),
            State::Found { uses: found, .. } => self.uses_list(uses, found, window, cx),
        };
        let mut said = Vec::new();
        if let State::Found {
            left_out, notes, ..
        } = &uses.state
        {
            if *left_out > 0 {
                said.push(format!("and {left_out} more are not listed"));
            }
            said.extend(notes.iter().cloned());
        }
        div()
            .id("proofread-uses-tab")
            .role(Role::Group)
            .test_support()
            .aria_label(format!("Uses of {}", uses.asked.pick.name))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(uses_header(uses, self, cx))
            .child(body)
            .children((!said.is_empty()).then(|| {
                let words = said.join("\n");
                div()
                    .id("proofread-uses-notes")
                    .role(Role::Note)
                    .test_support()
                    .aria_label(words.clone())
                    .flex_shrink_0()
                    .max_h(rems(8.))
                    .overflow_y_scroll()
                    .px(proofread_theme::INSET)
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child(words)
            }))
            .into_any_element()
    }

    fn uses_list(
        &self,
        uses: &Uses,
        found: &Rc<Vec<Use>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = Rc::new(uses.rows());
        if uses.reveal.take()
            && let Some(at) = rows.iter().position(|row| choice(row) == uses.chosen)
        {
            uses.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        let height = row_height(window);
        let sizes: Rc<Vec<Size<Pixels>>> =
            Rc::new(vec![size(gpui_kit::Pixels::ZERO, height); rows.len()]);
        let digits = found.iter().map(|used| used.found.line).max();
        let digits = digits.map_or(1, |line| line.to_string().len());
        let (found, chosen) = (Rc::clone(found), uses.chosen);
        let list = v_virtual_list(
            cx.entity(),
            "proofread-uses-list",
            sizes,
            move |this, range, window, cx| {
                // The list has the keyboard, not a button in it.
                let has_keyboard = this.history_focus.is_focused(window);
                let look = RowLook {
                    height,
                    digits,
                    has_keyboard,
                };
                range
                    .filter_map(|at| {
                        let row = rows.get(at)?;
                        let is_chosen = chosen.is_some() && choice(row) == chosen;
                        Some(use_row(row, &found, is_chosen, look, cx))
                    })
                    .collect()
            },
        )
        .track_scroll(&uses.scroll);
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(list)
            .vertical_scrollbar(&uses.scroll)
            .into_any_element()
    }

    /// Adds what the keys do in the list of uses to its pane.
    pub(super) fn bind_uses_keys<E: gpui_kit::InteractiveElement>(
        pane: E,
        cx: &mut Context<Self>,
    ) -> E {
        pane.on_action(cx.listener(|this, _: &PreviousUse, _, cx| this.step_use(-1, cx)))
            .on_action(cx.listener(|this, _: &NextUse, _, cx| this.step_use(1, cx)))
            .on_action(cx.listener(|this, _: &FirstUse, _, cx| this.step_use(isize::MIN, cx)))
            .on_action(cx.listener(|this, _: &LastUse, _, cx| this.step_use(isize::MAX, cx)))
            .on_action(cx.listener(|this, _: &OpenUse, window, cx| {
                this.open_chosen_use(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenUsesGroup, _, cx| {
                this.fold_chosen_group(true, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseUsesGroup, _, cx| {
                this.fold_chosen_group(false, cx);
            }))
            .on_action(cx.listener(|this, _: &LeaveUses, window, cx| {
                this.close_narrow_list(window, cx);
                this.focus_reading(window, cx);
            }))
    }
}

fn uses_header(uses: &Uses, this: &Proofread, cx: &mut Context<Proofread>) -> impl IntoElement {
    let name = uses.asked.pick.name.clone();
    let mut revision = uses.asked.ground.at_words();
    if uses.asked.side() == Side::Original {
        revision.push_str(", before the change");
    }
    let defined = uses.defined.as_ref().map(|defined| {
        let path = match &defined.source {
            proofread_language::Source::Tree(path) => this.shown_path(path),
            proofread_language::Source::Outside { label, .. } => label.clone(),
        };
        format!("{path}:{}", defined.line)
    });
    let theme = cx.theme();
    div()
        .id("proofread-uses-header")
        .test_support()
        .flex()
        .flex_shrink_0()
        .items_start()
        .gap_1()
        .pl(proofread_theme::INSET)
        .pr(proofread_theme::INSET_WITHIN)
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_size(proofread_theme::SMALL)
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-uses-name")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(format!("Uses of {name} {revision}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .min_w_0()
                        .h(rems(1.5))
                        .child(div().flex_shrink_0().child("Uses of"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .font_semibold()
                                .child(name),
                        ),
                )
                .child(
                    div()
                        .id("proofread-uses-revision")
                        .test_support()
                        .w_full()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(revision),
                )
                .children(defined.map(|place| {
                    let words = format!("Defined in {place}");
                    div()
                        .id("proofread-uses-defined")
                        .role(Role::Button)
                        .test_support()
                        .aria_label(words.clone())
                        .track_focus(&uses.defined_focus)
                        .border_2()
                        .ml_neg_0p5()
                        .border_color(gpui_kit::transparent_black())
                        .focus_visible(|style| style.border_color(theme.ring))
                        .max_w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .text_color(theme.muted_foreground)
                        .hover(|style| style.text_color(theme.foreground))
                        .tooltip({
                            let words = words.clone();
                            move |window, cx| Tooltip::new(words.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_defined(window, cx);
                        }))
                        .child(words)
                })),
        )
        .child(
            Button::new("proofread-uses-close")
                .small()
                .ghost()
                .icon(Icon::new(IconName::Close))
                .accessibility_label("Close the uses")
                .tooltip("Close the uses")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_uses_and_read(window, cx);
                })),
        )
}

fn uses_failure(failed: &Failed, cx: &mut Context<Proofread>) -> AnyElement {
    let Failed {
        problem,
        retry,
        settings,
    } = failed;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .px(proofread_theme::INSET)
        .py_2()
        .text_size(proofread_theme::SMALL)
        .child(
            div()
                .id("proofread-uses-problem")
                .role(Role::Alert)
                .test_support()
                .aria_label(problem.clone())
                .min_w_0()
                .whitespace_normal()
                .child(problem.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(retry.then(|| {
                    Button::new("proofread-uses-retry")
                        .small()
                        .outline()
                        .label("Try again")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.ask_for_uses_again(window, cx);
                        }))
                }))
                .children(settings.then(|| {
                    Button::new("proofread-uses-settings")
                        .small()
                        .outline()
                        .label("Settings\u{2026}")
                        .accessibility_label("Settings of code navigation")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_settings(Some(CODE_NAVIGATION.into()), window, cx);
                        }))
                })),
        )
        .into_any_element()
}

#[derive(Clone, Copy)]
struct RowLook {
    height: Pixels,
    /// How many the largest line number has.
    digits: usize,
    has_keyboard: bool,
}

fn use_row(
    row: &Row,
    uses: &[Use],
    is_chosen: bool,
    look: RowLook,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let line = |id: String, role: Role, label: String| {
        div()
            .id(gpui_kit::SharedString::from(id))
            .role(role)
            .test_support()
            .aria_label(label)
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .h(look.height)
            .pr(proofread_theme::INSET)
            .text_size(proofread_theme::SMALL)
            .whitespace_nowrap()
            .border_2()
            .border_color(proofread_theme::focus_outline(
                is_chosen && look.has_keyboard,
                theme,
            ))
            .when(is_chosen, |row| row.bg(theme.list_active))
    };
    match row {
        Row::Group {
            group,
            count,
            is_open,
        } => {
            let (group, open) = (*group, !is_open);
            let hover = theme.list_hover;
            line(
                format!("proofread-uses-group/{}", group.token()),
                Role::TreeItem,
                format!("{}, {count}", group.name()),
            )
            .aria_expanded(*is_open)
            .gap_1p5()
            .pl(proofread_theme::INSET_WITHIN)
            .when(!is_chosen, |row| row.hover(|style| style.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.fold_uses(group, open, cx);
            }))
            .child(
                Icon::new(if *is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3p5()
                .flex_shrink_0()
                .text_color(muted),
            )
            .child(div().font_semibold().child(group.name()))
            .child(div().text_color(muted).child(count.to_string()))
            .into_any_element()
        }
        Row::File { group, path } => line(
            format!("proofread-uses-file/{}/{path}", group.token()),
            Role::Label,
            path.clone(),
        )
        .pl(proofread_theme::at_base(26.))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis_middle()
                .font_medium()
                .child(path.clone()),
        )
        .into_any_element(),
        Row::Use(at) => {
            let (at, Some(used)) = (*at, uses.get(*at)) else {
                return div().into_any_element();
            };
            let (text, name) = uses::around_name(&used.found.text, &used.found.name);
            let mut label = format!("{}:{} {text}", used.file, used.found.line);
            if used.is_changed {
                label.push_str(", changed");
            }
            let hover = theme.list_hover;
            line(format!("proofread-use/{at}"), Role::TreeItem, label)
                .aria_selected(is_chosen)
                .gap_2()
                .pl(proofread_theme::at_base(26.))
                .when(!is_chosen, |row| row.hover(|style| style.bg(hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open_use(at, window, cx);
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .min_w(rems(look.digits as f32 * 0.5))
                        .text_right()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(muted)
                        .child(used.found.line.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(muted)
                        .child(marked(&text, &[name], theme.foreground)),
                )
                .children(
                    used.is_changed
                        .then(|| div().flex_shrink_0().text_color(muted).child("changed")),
                )
                .into_any_element()
        }
    }
}

impl Proofread {
    pub(super) fn close_uses_and_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_uses(cx);
        self.close_narrow_list(window, cx);
        self.focus_reading(window, cx);
    }
}
