//! The list of the overlay: what was found of a name, and its keys.

use std::cell::Cell;
use std::collections::BTreeSet;

use gpui_kit::component::Icon;
use proofread_comparison::Side;
use proofread_language::{Found, Source};
use proofread_ui_reader::files::row_height;
use proofread_ui_repositories::history::marked;

use super::code::Failed;
use super::settings_code::CODE_NAVIGATION;
use super::*;
use crate::found::{self, Group, InReview, Listed, Row};
use crate::{
    CloseFoundGroup, FirstFound, LastFound, NextFound, OpenFound, OpenFoundGroup, PreviousFound,
};

/// One of the two lists, as far as it is known, and where the reviewer is in it.
#[derive(Clone)]
pub(super) struct Listing {
    state: State,
    closed: BTreeSet<Group>,
    chosen: Option<Chosen>,
    /// The line that was chosen last: its file stays beside the list while a
    /// group is chosen.
    line: Option<usize>,
    /// A row to scroll to when the list is drawn next.
    reveal: Cell<bool>,
    scroll: VirtualListScrollHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    Group(Group),
    Line(usize),
}

#[derive(Clone)]
enum State {
    Working(String),
    Failed(Failed),
    Found {
        listed: Rc<Vec<Listed>>,
        left_out: usize,
        notes: Vec<String>,
    },
}

impl Listing {
    fn new(state: State) -> Self {
        Self {
            state,
            closed: BTreeSet::new(),
            chosen: None,
            line: None,
            reveal: Cell::new(false),
            scroll: VirtualListScrollHandle::new(),
        }
    }

    pub(super) fn working(words: String) -> Self {
        Self::new(State::Working(words))
    }

    pub(super) fn failed(failed: Failed) -> Self {
        Self::new(State::Failed(failed))
    }

    /// With this one chosen.
    pub(super) fn at(mut self, found: &Found) -> Self {
        let at = self
            .listed()
            .iter()
            .position(|listed| listed.found == *found);
        if let Some(at) = at {
            self.choose(Some(Chosen::Line(at)));
        }
        self
    }

    pub(super) fn is_working(&self) -> bool {
        matches!(self.state, State::Working(_))
    }

    pub(super) fn lacks_a_server(&self) -> bool {
        matches!(self.state, State::Failed(Failed { settings: true, .. }))
    }

    /// Nothing was found, or nothing can be.
    pub(super) fn has_nothing(&self) -> bool {
        !self.is_working() && self.listed().is_empty()
    }

    /// What is to be read beside the list.
    pub(super) fn found_to_read(&self) -> Option<&Found> {
        self.listed().get(self.line?).map(|listed| &listed.found)
    }

    pub(super) fn has_line_chosen(&self) -> bool {
        matches!(self.chosen, Some(Chosen::Line(_)))
    }

    fn count(&self) -> Option<usize> {
        match &self.state {
            State::Found {
                listed, left_out, ..
            } => Some(listed.len() + left_out),
            _ => None,
        }
    }

    fn listed(&self) -> &[Listed] {
        match &self.state {
            State::Found { listed, .. } => listed,
            _ => &[],
        }
    }

    fn rows(&self, has_groups: bool) -> Vec<Row> {
        if has_groups {
            found::rows(self.listed(), &self.closed)
        } else {
            found::plain_rows(self.listed())
        }
    }

    fn choose(&mut self, chosen: Option<Chosen>) {
        self.chosen = chosen;
        if let Some(Chosen::Line(at)) = chosen {
            self.line = Some(at);
        }
        self.reveal.set(true);
    }

    fn fold(&mut self, group: Group, open: bool) {
        if open {
            self.closed.remove(&group);
        } else {
            self.closed.insert(group);
        }
        self.choose(Some(Chosen::Group(group)));
    }
}

fn choice(row: &Row) -> Option<Chosen> {
    match row {
        Row::Group { group, .. } => Some(Chosen::Group(*group)),
        Row::Line(at) => Some(Chosen::Line(*at)),
        Row::File { .. } => None,
    }
}

impl Proofread {
    /// In the order of the review, with the first of them chosen.
    pub(super) fn list_found(
        &self,
        found: Vec<Found>,
        side: Side,
        left_out: usize,
        notes: Vec<String>,
        cx: &App,
    ) -> Listing {
        let listed = found::in_order(
            found,
            |path| self.shown_path(path),
            |found| self.standing_of(found, side, cx),
        );
        let first = (!listed.is_empty()).then_some(Chosen::Line(0));
        let mut listing = Listing::new(State::Found {
            listed: Rc::new(listed),
            left_out,
            notes,
        });
        listing.choose(first);
        listing
    }

    fn standing_of(&self, found: &Found, side: Side, cx: &App) -> InReview {
        let Source::Tree(path) = &found.source else {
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

    /// Changes the list in front, and shows what is chosen in it then.
    fn in_list(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Listing, bool)) {
        let Some(lookup) = self.lookup_mut() else {
            return;
        };
        let has_groups = lookup.asked().uses;
        if let Some(listing) = lookup.listing_mut() {
            change(listing, has_groups);
            self.show_chosen(cx);
            cx.notify();
        }
    }

    fn step_in_list(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.in_list(cx, |listing, has_groups| {
            let rows = listing.rows(has_groups);
            let choices: Vec<Chosen> = rows.iter().filter_map(choice).collect();
            let at = choices.iter().position(|it| Some(*it) == listing.chosen);
            let next = at.map_or(0, |at| at.saturating_add_signed(delta));
            if let Some(chosen) = choices.get(next.min(choices.len().saturating_sub(1))) {
                listing.choose(Some(*chosen));
            }
        });
    }

    fn fold_chosen_group(&mut self, open: bool, cx: &mut Context<Self>) {
        self.in_list(cx, |listing, has_groups| {
            let group = match listing.chosen {
                Some(Chosen::Group(group)) => Some(group),
                // Opening is of no use to a row that is in an open group.
                Some(Chosen::Line(at)) if !open => listing.listed().get(at).map(|it| it.group),
                _ => None,
            };
            if let Some(group) = group.filter(|_| has_groups) {
                listing.fold(group, open);
            }
        });
    }

    fn open_chosen_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.lookup().and_then(|lookup| lookup.listing()?.chosen);
        match chosen {
            Some(Chosen::Group(_)) => self.in_list(cx, |listing, _| {
                if let Some(Chosen::Group(group)) = listing.chosen {
                    let is_closed = listing.closed.contains(&group);
                    listing.fold(group, is_closed);
                }
            }),
            Some(Chosen::Line(_)) => self.open_chosen(window, cx),
            None => {}
        }
    }

    pub(super) fn lookup_column(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(lookup) = self.lookup() else {
            return div().into_any_element();
        };
        let (asked, listing) = (lookup.asked(), lookup.listing());
        let name = &asked.pick.name;
        let body = listing.map(|listing| match &listing.state {
            State::Working(words) => {
                super::loading::busy_line("proofread-lookup-working", words.clone(), cx)
                    .px(proofread_theme::INSET)
                    .py_2()
                    .into_any_element()
            }
            State::Failed(failed) => failure(failed, cx),
            State::Found { listed, .. } if listed.is_empty() => Self::column_note(
                "proofread-lookup-none",
                if asked.uses {
                    format!("No uses of {name} found.")
                } else {
                    format!("No definition of {name} found.")
                },
                cx,
            ),
            State::Found { listed, .. } => self.found_list(listing, listed, asked.uses, window, cx),
        });
        let mut said = Vec::new();
        if let Some(State::Found {
            left_out, notes, ..
        }) = listing.map(|listing| &listing.state)
        {
            if *left_out > 0 {
                said.push(format!("and {left_out} more are not listed"));
            }
            said.extend(notes.iter().cloned());
        }
        let count = listing.and_then(Listing::count);
        let counts = if asked.uses {
            [None, count]
        } else {
            [count, None]
        };
        let tabs = super::column::tab_strip(
            "proofread-lookup-tabs",
            vec![("Definitions", counts[0]), ("Uses", counts[1])],
            Some(usize::from(asked.uses)),
            cx.listener(|this, index: &usize, window, cx| this.show_kind(*index == 1, window, cx)),
            cx,
        );
        let is_list = listing.is_some_and(|listing| !listing.listed().is_empty());
        let focus = self.code.overlay.as_ref().map(|open| &open.list_focus);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    // The file's header is beside it.
                    .h(proofread_theme::BAND)
                    .px(proofread_theme::INSET)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(super::column::tabs_over_the_list(tabs, None, true)),
            )
            .child(
                div()
                    .id("proofread-lookup-list")
                    .role(if is_list { Role::Tree } else { Role::Group })
                    .test_support()
                    .aria_label(if asked.uses {
                        format!("Uses of {name}")
                    } else {
                        format!("Definitions of {name}")
                    })
                    .when_some(focus, |list, focus| list.track_focus(focus))
                    .when(is_list, |list| list.key_context(crate::FOUND_KEY_CONTEXT))
                    .map(|list| bind_keys(list, cx))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .children(body),
            )
            .children((!said.is_empty()).then(|| {
                let words = said.join("\n");
                div()
                    .id("proofread-lookup-notes")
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

    fn found_list(
        &self,
        listing: &Listing,
        listed: &Rc<Vec<Listed>>,
        has_groups: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = Rc::new(listing.rows(has_groups));
        if listing.reveal.take()
            && let Some(at) = rows.iter().position(|row| choice(row) == listing.chosen)
        {
            listing.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        let height = row_height(window);
        let sizes: Rc<Vec<Size<Pixels>>> =
            Rc::new(vec![size(gpui_kit::Pixels::ZERO, height); rows.len()]);
        let digits = listed.iter().map(|listed| listed.found.line).max();
        let digits = digits.map_or(1, |line| line.to_string().len());
        let (listed, chosen) = (Rc::clone(listed), listing.chosen);
        let list = v_virtual_list(
            cx.entity(),
            "proofread-lookup-rows",
            sizes,
            move |this, range, window, cx| {
                let focus = this.code.overlay.as_ref().map(|open| &open.list_focus);
                let look = RowLook {
                    height,
                    digits,
                    has_keyboard: focus.is_some_and(|focus| focus.is_focused(window)),
                };
                range
                    .filter_map(|at| {
                        let row = rows.get(at)?;
                        let is_chosen = chosen.is_some() && choice(row) == chosen;
                        Some(found_row(row, &listed, is_chosen, look, cx))
                    })
                    .collect()
            },
        )
        .track_scroll(&listing.scroll);
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(list)
            .vertical_scrollbar(&listing.scroll)
            .into_any_element()
    }
}

fn bind_keys<E: gpui_kit::InteractiveElement>(list: E, cx: &mut Context<Proofread>) -> E {
    list.on_action(cx.listener(|this, _: &PreviousFound, _, cx| this.step_in_list(-1, cx)))
        .on_action(cx.listener(|this, _: &NextFound, _, cx| this.step_in_list(1, cx)))
        .on_action(cx.listener(|this, _: &FirstFound, _, cx| this.step_in_list(isize::MIN, cx)))
        .on_action(cx.listener(|this, _: &LastFound, _, cx| this.step_in_list(isize::MAX, cx)))
        .on_action(cx.listener(|this, _: &OpenFound, window, cx| {
            this.open_chosen_row(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenFoundGroup, _, cx| {
            this.fold_chosen_group(true, cx);
        }))
        .on_action(cx.listener(|this, _: &CloseFoundGroup, _, cx| {
            this.fold_chosen_group(false, cx);
        }))
}

fn failure(failed: &Failed, cx: &mut Context<Proofread>) -> AnyElement {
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
                .id("proofread-lookup-problem")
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
                    Button::new("proofread-lookup-retry")
                        .small()
                        .outline()
                        .label("Try again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.look_up_again(cx);
                        }))
                }))
                .children(settings.then(|| {
                    Button::new("proofread-lookup-settings")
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

fn found_row(
    row: &Row,
    listed: &[Listed],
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
                format!("proofread-lookup-group/{}", group.token()),
                Role::TreeItem,
                format!("{}, {count}", group.name()),
            )
            .aria_expanded(*is_open)
            .aria_selected(is_chosen)
            .gap_1p5()
            .pl(proofread_theme::INSET_WITHIN)
            .when(!is_chosen, |row| row.hover(|style| style.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.in_list(cx, |listing, _| listing.fold(group, open));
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
            format!("proofread-lookup-file/{}/{path}", group.token()),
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
        Row::Line(at) => {
            let (at, Some(listed)) = (*at, listed.get(*at)) else {
                return div().into_any_element();
            };
            let (text, name) = found::around_name(&listed.found.text, &listed.found.name);
            let mut label = format!("{}:{} {text}", listed.file, listed.found.line);
            if listed.is_changed {
                label.push_str(", changed");
            }
            let hover = theme.list_hover;
            line(format!("proofread-lookup-line/{at}"), Role::TreeItem, label)
                .aria_selected(is_chosen)
                .gap_2()
                .pl(proofread_theme::at_base(26.))
                .when(!is_chosen, |row| row.hover(|style| style.bg(hover)))
                .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                    this.in_list(cx, |listing, _| listing.choose(Some(Chosen::Line(at))));
                    if click.click_count() == 2 {
                        this.show_in_diff(window, cx);
                    }
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .min_w(rems(look.digits as f32 * 0.5))
                        .text_right()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(muted)
                        .child(listed.found.line.to_string()),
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
                    listed
                        .is_changed
                        .then(|| div().flex_shrink_0().text_color(muted).child("changed")),
                )
                .into_any_element()
        }
    }
}
