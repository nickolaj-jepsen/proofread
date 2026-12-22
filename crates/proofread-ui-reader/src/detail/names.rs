use gpui_kit::component::diff::{DiffSpanHighlight, DiffTextPosition};
use gpui_kit::{Modifiers, SharedString};

use super::*;
use crate::NAMES_KEY_CONTEXT;
use crate::names::{NameAsk, NamePick, name_at, names_in};
use crate::{ChooseName, LeaveNames, NextName, PreviousName};

#[derive(Default)]
pub(super) struct Names {
    /// Whether names can be asked about in the file at this path.
    has_language: Option<fn(&str) -> bool>,
    hovered: Option<ShownName>,
    /// The one that was clicked, until the reviewer is at another line.
    at_hand: Option<ShownName>,
    choosing: Option<Choosing>,
}

/// A name as the diff draws it.
#[derive(Clone, PartialEq)]
struct ShownName {
    at: DiffLinePosition,
    text: SharedString,
    bytes: std::ops::Range<usize>,
}

impl ShownName {
    fn words(&self) -> &str {
        &self.text[self.bytes.clone()]
    }
}

/// With the keyboard, along one line.
struct Choosing {
    at: DiffLinePosition,
    text: SharedString,
    names: Vec<std::ops::Range<usize>>,
    chosen: usize,
    uses: bool,
}

impl Choosing {
    fn name(&self) -> ShownName {
        ShownName {
            at: self.at.clone(),
            text: self.text.clone(),
            bytes: self.names[self.chosen].clone(),
        }
    }
}

impl ReviewDetail {
    /// Which files have names that can be asked about, by path. Without one,
    /// names are plain text.
    pub fn set_names(&mut self, has_language: Option<fn(&str) -> bool>, cx: &mut Context<Self>) {
        let is_same = match (self.names.has_language, has_language) {
            (Some(held), Some(new)) => std::ptr::fn_addr_eq(held, new),
            (None, None) => true,
            _ => false,
        };
        if !is_same {
            self.names = Names {
                has_language,
                ..Names::default()
            };
            cx.notify();
        }
    }

    /// For every comparison, also one that no finding can be written on.
    pub(super) fn with_names(
        &self,
        diff: Diff,
        detail: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> Diff {
        if self.names.has_language.is_none() {
            return diff;
        }
        let (hovering, clicking) = (detail.clone(), detail.clone());
        let owner = self.owner.clone();
        diff.span_highlights(self.name_highlights(window, cx))
            .when(self.hovered_name(window, cx).is_some(), |diff| {
                diff.text_cursor(gpui_kit::CursorStyle::PointingHand)
            })
            .on_text_hover(move |hit, modifiers, window, cx| {
                let at = window.mouse_position();
                let hit = hit.filter(|_| !hovering.read(cx).scroll.is_under_the_header(at));
                hovering.update(cx, |this, cx| this.hover_text(hit, modifiers, cx));
            })
            .on_text_click(move |hit, click, _, cx| {
                if (clicking.read(cx).scroll).is_under_the_header(click.position()) {
                    return false;
                }
                let owner = owner.clone();
                clicking.update(cx, |this, cx| this.click_text(hit, click, owner, cx))
            })
    }

    fn has_names(&self) -> bool {
        self.names.has_language.is_some()
    }

    pub(super) fn forget_names(&mut self) {
        self.names.hovered = None;
        self.names.at_hand = None;
        self.names.choosing = None;
    }

    pub(super) fn forget_hovered_name(&mut self, cx: &mut Context<Self>) {
        if self.names.hovered.take().is_some() {
            cx.notify();
        }
    }

    /// The reviewer is at this line now, or at none.
    pub(super) fn leave_line_for(&mut self, line: Option<&DiffLinePosition>) {
        self.names.choosing = None;
        self.names.at_hand.take_if(|name| line != Some(&name.at));
        self.going_to = None;
    }

    pub(super) fn leave_names(&mut self, cx: &mut Context<Self>) {
        if self.names.choosing.take().is_some() {
            cx.notify();
        }
    }

    fn has_language(&self, path: &str) -> bool {
        self.names.has_language.is_some_and(|has| has(path))
    }

    fn name_under(&self, hit: &DiffTextPosition) -> Option<ShownName> {
        if !self.has_language(hit.position().path()) {
            return None;
        }
        // The pointer is on the character itself, not after it.
        let bytes = name_at(hit.text(), hit.offset()).filter(|it| it.contains(&hit.offset()))?;
        Some(ShownName {
            at: hit.position().clone(),
            text: hit.text().clone(),
            bytes,
        })
    }

    fn hover_text(
        &mut self,
        hit: Option<&DiffTextPosition>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let hovered = hit
            .filter(|_| modifiers.secondary(cx))
            .and_then(|hit| self.name_under(hit));
        if self.names.hovered != hovered {
            self.names.hovered = hovered;
            cx.notify();
        }
    }

    /// Whether the click asked about a name, so that it selects no line.
    fn click_text(
        &mut self,
        hit: &DiffTextPosition,
        click: &ClickEvent,
        owner: Option<ReviewKey>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.leave_names(cx);
        let name = self.name_under(hit);
        self.names.at_hand.clone_from(&name);
        let Some(name) = name.filter(|_| click.modifiers().secondary(cx)) else {
            return false;
        };
        if click.click_count() == 1 {
            self.ask_about(&name, false, owner, cx);
        }
        true
    }

    fn ask_about(
        &mut self,
        name: &ShownName,
        uses: bool,
        owner: Option<ReviewKey>,
        cx: &mut Context<Self>,
    ) {
        self.leave_names(cx);
        self.names.at_hand = Some(name.clone());
        let pick = self.pick_of(name);
        let ask = if uses {
            NameAsk::Uses(pick)
        } else {
            NameAsk::Definition(pick)
        };
        cx.emit(DetailAsk {
            review: owner,
            event: DetailEvent::Name(ask),
        });
    }

    fn pick_of(&self, name: &ShownName) -> NamePick {
        let (path, side) = (name.at.path().to_string(), side_of(name.at.side()));
        NamePick {
            bytes: self
                .bytes_in_the_file(name, &path, side)
                .unwrap_or_else(|| name.bytes.clone()),
            name: name.words().to_owned(),
            line: name.at.line(),
            path,
            side,
        }
    }

    /// With whitespace hidden, a line of the old side is worded as the new side
    /// has it, so the name can stand elsewhere in the line of the file itself.
    fn bytes_in_the_file(
        &self,
        name: &ShownName,
        path: &str,
        side: Side,
    ) -> Option<std::ops::Range<usize>> {
        let file = self.shown_at(path)?;
        if file.whitespace_hidden == 0 || side == Side::Modified {
            return None;
        }
        let line = self
            .text_of(&file.file, side)?
            .lines()
            .nth(name.at.line().checked_sub(1)?)?;
        let place = { names_in(&name.text).into_iter() }.position(|bytes| bytes == name.bytes)?;
        let bytes = names_in(line).into_iter().nth(place)?;
        (&line[bytes.clone()] == name.words()).then_some(bytes)
    }

    /// The whole text of one side of a file, when it was read.
    pub(super) fn text_of(&self, file: &FileId, side: Side) -> Option<&str> {
        let changed = self.comparison.as_ref()?.file(file)?;
        let side = match side {
            Side::Original => changed.original(),
            Side::Modified => changed.modified(),
        };
        side.version()?.content().as_text()
    }

    /// The text of a line that the diff holds, which can be in a closed fold.
    fn line_text(&self, line: &DiffLinePosition) -> Option<SharedString> {
        let file = self.shown_at(line.path())?;
        let side = side_of(line.side());
        // The diff lists an unchanged line once, on the new side.
        let spot = { file.lines.iter() }
            .find(|held| held.on(side) == Some(line.line()))?
            .spot()?;
        let listed = DiffLinePosition::new(line.path().clone(), diff_side(spot.side), spot.line);
        { file.document.source_lines() }
            .find(|(at, _)| *at == listed)
            .map(|(_, text)| text.clone())
    }

    /// Whether the file of this line is open on screen, or a scroll away.
    fn draws_file_of(&self, line: &DiffLinePosition) -> bool {
        let path = line.path().as_str();
        !self.scroll.is_collapsed(path)
            && self.scroll.index_of(path).is_some_and(|index| {
                self.layout() == Layout::Continuous || index == self.scroll.file()
            })
    }

    /// The name that was clicked, while it is still where it was.
    fn name_at_hand(&self) -> Option<&ShownName> {
        self.names.at_hand.as_ref().filter(|name| {
            self.draws_file_of(&name.at) && self.line_text(&name.at).as_ref() == Some(&name.text)
        })
    }

    /// Asks where a name is defined, or for its uses: the chosen one, or the
    /// one clicked last. Without either the keyboard goes to the names of the
    /// selected line, for one to be chosen. `false` when there is none.
    pub fn ask_of_name(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.has_names() || self.shown.is_none() {
            return false;
        }
        let known = match &self.names.choosing {
            Some(choosing) => Some(choosing.name()),
            None => self.name_at_hand().cloned(),
        };
        match known {
            Some(name) => {
                self.ask_about(&name, uses, self.owner.clone(), cx);
                true
            }
            None => self.choose_on_line(uses, window, cx),
        }
    }

    fn choose_on_line(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let position =
            |pick: LinePick| DiffLinePosition::new(pick.path, diff_side(pick.side), pick.line);
        let selected = self
            .selected_line(cx)
            .map(position)
            .filter(|line| self.draws_file_of(line));
        let line = match selected {
            Some(line) => line,
            None => {
                let is_readable = self
                    .selected()
                    .is_some_and(|file| self.has_language(&file.path));
                let Some(line) = is_readable
                    .then(|| self.select_current_line(window, cx))
                    .flatten()
                else {
                    return false;
                };
                position(line)
            }
        };
        let line = self.as_drawn(line);
        if !self.has_language(line.path()) {
            return false;
        }
        let Some(text) = self.line_text(&line) else {
            return false;
        };
        let names = names_in(&text);
        if names.is_empty() {
            return false;
        }
        if self.diff.read(cx).selected_lines().is_none() {
            self.select_line(&line, cx);
        }
        self.focus_diff(window, cx);
        self.reveal = Some(line.clone());
        self.names.choosing = Some(Choosing {
            at: line,
            text,
            names,
            chosen: 0,
            uses,
        });
        cx.notify();
        true
    }

    /// One column draws an unchanged line as one of the new side.
    fn as_drawn(&self, line: DiffLinePosition) -> DiffLinePosition {
        if self.drawn_split() || line.side() == DiffSide::Modified {
            return line;
        }
        let modified = self.shown_at(line.path()).and_then(|file| {
            { file.lines.iter() }
                .find(|held| held.on(Side::Original) == Some(line.line()))?
                .on(Side::Modified)
        });
        match modified {
            Some(number) => DiffLinePosition::new(line.path().clone(), DiffSide::Modified, number),
            None => line,
        }
    }

    pub(super) fn select_line(&mut self, line: &DiffLinePosition, cx: &mut Context<Self>) {
        let (path, side, number) = (line.path().clone(), line.side(), line.line());
        self.picked = Some(LinePick::one(path.to_string(), side_of(side), number));
        let range = DiffLineRange::new(path, side, number, number);
        self.diff
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
    }

    fn step_name(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(choosing) = &mut self.names.choosing else {
            return;
        };
        let last = choosing.names.len() - 1;
        let next = if forward {
            (choosing.chosen + 1).min(last)
        } else {
            choosing.chosen.saturating_sub(1)
        };
        if next != choosing.chosen {
            choosing.chosen = next;
            cx.notify();
        }
    }

    /// The keys that choose a name are the names' own only while the diff has
    /// the keyboard.
    pub(super) fn keep_choosing_while_focused(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.names.choosing.is_some() && !self.diff.read(cx).focus_handle(cx).is_focused(window)
        {
            self.names.choosing = None;
            Self::notify_after_the_draw(cx);
        }
    }

    pub(super) fn with_name_keys(
        &self,
        region: gpui_kit::Div,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let Some(choosing) = &self.names.choosing else {
            return region;
        };
        let words = format!(
            "{}, name {} of {} on the line",
            choosing.name().words(),
            choosing.chosen + 1,
            choosing.names.len()
        );
        region
            .key_context(NAMES_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &PreviousName, _, cx| this.step_name(false, cx)))
            .on_action(cx.listener(|this, _: &NextName, _, cx| this.step_name(true, cx)))
            .on_action(cx.listener(|this, _: &LeaveNames, _, cx| this.leave_names(cx)))
            .on_action(cx.listener(|this, _: &ChooseName, _, cx| {
                let chosen = this.names.choosing.as_ref();
                if let Some((name, uses)) = chosen.map(|held| (held.name(), held.uses)) {
                    this.ask_about(&name, uses, this.owner.clone(), cx);
                }
            }))
            .child(
                div()
                    .id("proofread-chosen-name")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_0p5()
                    .h_0p5(),
            )
    }

    fn name_highlights(&self, window: &Window, cx: &App) -> Vec<DiffSpanHighlight> {
        let theme = cx.theme();
        let chosen = self.names.choosing.as_ref().map(|choosing| {
            let name = choosing.name();
            DiffSpanHighlight::new(name.at, name.bytes)
                .with_background(theme.ring.opacity(0.4))
                .with_underline()
        });
        let hovered = self.hovered_name(window, cx).map(|name| {
            DiffSpanHighlight::new(name.at.clone(), name.bytes.clone())
                .with_background(gpui_kit::transparent_black())
                .with_foreground(theme.link)
                .with_underline()
        });
        chosen.into_iter().chain(hovered).collect()
    }

    /// The diff hears of a key let go only while it has the keyboard, so the
    /// key is asked for again.
    fn hovered_name(&self, window: &Window, cx: &App) -> Option<&ShownName> {
        let is_held = window.modifiers().secondary(cx);
        self.names.hovered.as_ref().filter(|_| is_held)
    }

    /// Where the reviewer is, to come back to: the name or the line at hand, or
    /// the line at the top of the view.
    pub fn place_at_hand(&self, cx: &App) -> Option<(String, Side, usize)> {
        let of =
            |line: &DiffLinePosition| (line.path().to_string(), side_of(line.side()), line.line());
        if let Some(name) = self.name_at_hand() {
            return Some(of(&name.at));
        }
        let is_where_it_was = || self.let_go_at.as_ref() == Some(&self.scroll.top_lines(cx));
        let selected = match self.diff.read(cx).selected_lines() {
            Some(range) => Some(self.run_selected(&range)),
            None => self.picked.clone().filter(|_| is_where_it_was()),
        };
        match selected {
            Some(pick) => Some((pick.path, pick.side, pick.line)),
            None => { self.scroll.line_put_at_top(cx) }
                .or_else(|| self.scroll.top_line(cx))
                .as_ref()
                .map(of),
        }
    }
}
