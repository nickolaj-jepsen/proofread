//! A whole file that the review does not change, to be read beside it.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, StyledExt as _};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffChangeIndicator, DiffDecoration, DiffEvent, DiffFile,
    DiffHunkSeparator, DiffLinePosition, DiffLineRange, DiffSide, DiffState, DiffTextPosition,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, CursorStyle, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, Role, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, relative,
};
use proofread_comparison::Side;

use crate::code_card::{self, CardState, CodeCard, NameHandler};
use crate::name_choice::{NameChoice, ShownName};
use crate::names::{NameAsk, NamePick};
use crate::syntax::{Colours, DiffHighlighter, NO_SYNTAX};
use crate::{
    ChooseName, CloseCodeCard, LeaveNames, NAMES_KEY_CONTEXT, NextName, PreviousName,
    ShowDefinition, ShowUses,
};

pub const SOURCE_KEY_CONTEXT: &str = "ProofreadSource";

gpui_kit::actions!(proofread, [LeaveSource]);

/// Colouring more than this takes seconds, for a file that was generated.
const COLOURED_MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceText {
    /// The path in the repository, or the name of a dependency's file.
    pub path: String,
    /// `at a1b2c3d`, or `of serde 1.0.219`.
    pub revision: String,
    pub text: Arc<str>,
    /// The one-based line to be at.
    pub line: usize,
    pub standing: SourceStanding,
}

/// What the file is to the review that it is read beside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceStanding {
    Unchanged,
    /// The review changes it, but its diff does not show the line.
    Changed,
    Outside,
}

impl SourceStanding {
    fn words(self) -> &'static str {
        match self {
            Self::Unchanged => "Not changed in this review",
            Self::Changed => "Changed in this review",
            Self::Outside => "Outside this repository",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceEvent {
    /// The picks in it are on [`proofread_comparison::Side::Modified`], and
    /// their path is the page's.
    Name(NameAsk),
    Back,
    /// The text is to be read again.
    Retry,
}

enum Stage {
    Empty,
    Loading {
        path: String,
        revision: String,
    },
    Failed {
        path: String,
        revision: String,
        problem: String,
    },
    Shown(SourceText),
}

/// What the page last had room for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    rows: usize,
    /// Characters of a line in one row.
    columns: usize,
}

pub struct SourcePage {
    diff: Entity<DiffState>,
    stage: Stage,
    has_language: Option<fn(&str) -> bool>,
    names: NameChoice,
    card: Option<CodeCard>,
    card_focus: FocusHandle,
    /// The card is new: it takes the keyboard if the page has it.
    is_card_new: bool,
    /// Holds the keyboard while there is no text to hold it.
    focus: FocusHandle,
    wrap: bool,
    size: Option<Size<Pixels>>,
    /// A line to be brought where it is read well, once there is a size.
    landing: Option<usize>,
    /// The text has not been laid out yet. The Kit learns its width while it
    /// is drawn, and its call for another frame is lost there.
    is_new: bool,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<SourceEvent> for SourcePage {}

impl Focusable for SourcePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SourcePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut colours = Colours::of(cx.theme());
        let highlighter = DiffHighlighter::default();
        let diff = cx.new(|cx| {
            DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_inline_unit(None)
                .with_syntax_highlighter(highlighter.highlighter(colours.clone()))
        });
        let recolour = cx.observe_global::<Theme>(move |this, cx| {
            let now = Colours::of(cx.theme());
            if !colours.same_as(&now) {
                colours = now.clone();
                let highlighter = highlighter.highlighter(now);
                this.diff
                    .update(cx, |diff, cx| diff.set_syntax_highlighter(highlighter, cx));
            }
        });
        let follow = cx.subscribe(&diff, |this, _, event: &DiffEvent, cx| match event {
            DiffEvent::SelectionChanged(range) => {
                let line = range.as_ref().map(|range| this.position(range.end()));
                this.names.leave_line_for(line.as_ref());
                cx.notify();
            }
            DiffEvent::Scrolled if this.names.hover(None) => cx.notify(),
            _ => {}
        });
        // Only the lines on screen are drawn, so a card with the keyboard can
        // scroll out of the window's reach.
        let keep = cx.on_focus_lost(window, |this, window, cx| {
            if this.card_focus.is_focused(window) {
                this.focus_text(window, cx);
            }
        });
        Self {
            diff,
            stage: Stage::Empty,
            has_language: None,
            names: NameChoice::default(),
            card: None,
            card_focus: cx.focus_handle().tab_stop(true),
            is_card_new: false,
            focus: cx.focus_handle(),
            wrap: true,
            size: None,
            landing: None,
            is_new: false,
            _subscriptions: [recolour, follow, keep],
        }
    }

    /// Shows a file at its line. A card and a choice of names that were on the
    /// page are gone.
    pub fn show(&mut self, source: SourceText, cx: &mut Context<Self>) {
        let is_shown = matches!(&self.stage, Stage::Shown(held)
            if held.path == source.path && held.text == source.text);
        self.forget();
        self.landing = Some(source.line.max(1));
        self.is_new = true;
        let file = (!is_shown).then(|| {
            let file = DiffFile::unchanged(source.path.clone(), &source.text);
            if source.text.len() > COLOURED_MAX_BYTES {
                file.with_language(NO_SYNTAX)
            } else {
                file
            }
        });
        self.stage = Stage::Shown(source);
        self.diff.update(cx, |diff, cx| {
            if let Some(file) = file {
                diff.set_files([file], cx);
            }
            diff.set_selected_lines(None, cx);
        });
        cx.notify();
    }

    /// The text of this file is on its way.
    pub fn show_loading(
        &mut self,
        path: impl Into<String>,
        revision: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.forget();
        self.stage = Stage::Loading {
            path: path.into(),
            revision: revision.into(),
        };
        cx.notify();
    }

    /// The text of the file on show or on its way could not be read, for this
    /// reason, in a sentence.
    pub fn show_problem(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        let (path, revision) = self.file();
        self.stage = Stage::Failed {
            path: path.to_owned(),
            revision: revision.to_owned(),
            problem: problem.into(),
        };
        self.forget();
        cx.notify();
    }

    pub fn source(&self) -> Option<&SourceText> {
        match &self.stage {
            Stage::Shown(source) => Some(source),
            _ => None,
        }
    }

    /// Which files have names that can be asked about, by path. Without one,
    /// names are plain text.
    pub fn set_names(&mut self, has_language: Option<fn(&str) -> bool>, cx: &mut Context<Self>) {
        let is_same = match (self.has_language, has_language) {
            (Some(held), Some(new)) => std::ptr::fn_addr_eq(held, new),
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        self.has_language = has_language;
        self.names = NameChoice::default();
        cx.notify();
    }

    /// Whether a long line takes several rows instead of scrolling sideways.
    pub fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.wrap = wrap;
            cx.notify();
        }
    }

    /// The card is drawn under its name's line when its path is the page's.
    pub fn set_code_card(&mut self, card: Option<CodeCard>, cx: &mut Context<Self>) {
        if self.card == card {
            return;
        }
        let is_of = |held: &CodeCard, card: &CodeCard| held.pick == card.pick;
        self.is_card_new = match (&self.card, &card) {
            (Some(held), Some(card)) if is_of(held, card) => self.is_card_new,
            (_, card) => card.is_some(),
        };
        self.card = card;
        cx.notify();
    }

    /// The line the reviewer is at, to come back to.
    pub fn line_at_hand(&self, window: &Window, cx: &App) -> Option<usize> {
        self.current_line(window, cx)
    }

    /// Asks where a name is defined, or for its uses: the one being chosen, or
    /// the one at hand. Without either the keyboard goes to the names of the
    /// selected line, for one to be chosen. `false` when there is none.
    pub fn ask_of_name(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.has_names() {
            return false;
        }
        let known = match self.names.choose() {
            Some((name, _)) => Some(name),
            None => self.names.at_hand().cloned(),
        };
        if let Some(name) = known {
            self.ask_about(&name, uses, cx);
            return true;
        }
        let Some(line) = self.current_line(window, cx) else {
            return false;
        };
        self.select_line(line, cx);
        let started = match (self.line_text(line, cx), &self.stage) {
            (Some(text), Stage::Shown(_)) => self.names.start(&self.position(line), &text, uses),
            _ => false,
        };
        self.focus_text(window, cx);
        self.reveal(line, window, cx);
        cx.notify();
        started
    }

    pub fn move_selected_line(
        &mut self,
        delta: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.lines(cx);
        let selected = self.diff.read(cx).selected_lines();
        let Some(at) = self.current_line(window, cx) else {
            return;
        };
        let (start, line) = match selected {
            Some(range) => {
                let line = at.saturating_add_signed(delta).clamp(1, last);
                (if extend { range.start() } else { line }, line)
            }
            None => (at, at),
        };
        self.select(start, line, cx);
        self.reveal(line, window, cx);
    }

    fn forget(&mut self) {
        self.names = NameChoice::default();
        self.card = None;
        self.is_card_new = false;
        self.landing = None;
    }

    fn file(&self) -> (&str, &str) {
        match &self.stage {
            Stage::Empty => ("", ""),
            Stage::Loading { path, revision } | Stage::Failed { path, revision, .. } => {
                (path, revision)
            }
            Stage::Shown(source) => (&source.path, &source.revision),
        }
    }

    fn has_names(&self) -> bool {
        let is_known = |source: &SourceText| self.has_language.is_some_and(|has| has(&source.path));
        self.source().is_some_and(is_known)
    }

    fn lines(&self, cx: &App) -> usize {
        let files = self.diff.read(cx).files();
        files.first().map_or(0, |file| file.source_lines().count())
    }

    fn line_text(&self, line: usize, cx: &App) -> Option<SharedString> {
        let file = self.diff.read(cx).files().first()?;
        let (_, text) = file.source_lines().nth(line.checked_sub(1)?)?;
        Some(text.clone())
    }

    fn position(&self, line: usize) -> DiffLinePosition {
        DiffLinePosition::new(self.file().0.to_owned(), DiffSide::Modified, line)
    }

    fn select(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        self.names.leave_line_for(Some(&self.position(end)));
        let range = DiffLineRange::new(self.file().0.to_owned(), DiffSide::Modified, start, end);
        self.diff
            .update(cx, |diff, cx| diff.set_selected_lines(Some(range), cx));
        cx.notify();
    }

    fn select_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.select(line, line, cx);
    }

    /// The line the reviewer is at: the selected one, or the one that was gone
    /// to while it is on screen, or the first on screen.
    fn current_line(&self, window: &Window, cx: &App) -> Option<usize> {
        let source = self.source()?;
        let last = self.lines(cx);
        if last == 0 {
            return None;
        }
        if let Some(range) = self.diff.read(cx).selected_lines() {
            return Some(range.end().min(last));
        }
        let line = source.line.clamp(1, last);
        if self.landing.is_some() || self.is_on_screen(line, 1, window, cx) {
            return Some(line);
        }
        self.top_line(cx).or(Some(line))
    }

    fn top_line(&self, cx: &App) -> Option<usize> {
        let top = self.diff.read(cx).top_visible_line(DiffSide::Modified)?;
        Some(top.line())
    }

    fn focus_text(&self, window: &mut Window, cx: &mut App) {
        let focus = match &self.stage {
            Stage::Shown(_) => self.diff.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        };
        focus.focus(window, cx);
    }

    fn room(&self, window: &Window, cx: &App) -> Option<Room> {
        let size = self.size?;
        let theme = cx.theme();
        let rem = window.rem_size();
        // As the Kit sets the code and its line numbers.
        let font_size = rem * (theme.mono_font_size.as_f32() / 16.);
        let digits = self.lines(cx).max(1).ilog10() + 1;
        let gutter = font_size * 0.7 * digits as f32 + rem * 2.;
        let system = window.text_system();
        let font = system.resolve_font(&gpui_kit::font(theme.mono_font_family.clone()));
        let advance = system.ch_advance(font, font_size).unwrap_or(font_size);
        Some(Room {
            rows: (size.height / (font_size * 1.6)) as usize,
            columns: (((size.width - gutter) / advance) as usize).max(1),
        })
    }

    /// The highest line with no more than `rows` between it and `line`.
    fn line_above(&self, line: usize, rows: usize, room: Room, cx: &App) -> usize {
        let files = self.diff.read(cx).files();
        let Some(file) = files.first() else {
            return line;
        };
        let first = line.saturating_sub(rows).max(1);
        let above: Vec<usize> = file
            .source_lines()
            .skip(first - 1)
            .take(line - first)
            .map(|(_, text)| {
                if self.wrap {
                    text.chars().count().div_ceil(room.columns).max(1)
                } else {
                    1
                }
            })
            .collect();
        let mut taken = 0;
        let fitting = above.iter().rev().take_while(|height| {
            taken += **height;
            taken <= rows
        });
        line - fitting.count()
    }

    /// Whether this line and `rows` from it on are on screen.
    fn is_on_screen(&self, line: usize, rows: usize, window: &Window, cx: &App) -> bool {
        let (Some(room), Some(top)) = (self.room(window, cx), self.top_line(cx)) else {
            return false;
        };
        line >= top && self.line_above(line, room.rows.saturating_sub(rows), room, cx) <= top
    }

    /// Scrolls no further than it takes to have the line on screen.
    fn reveal(&mut self, line: usize, window: &Window, cx: &mut Context<Self>) {
        if self.landing.is_some() || self.is_on_screen(line, 1, window, cx) {
            return;
        }
        let is_above = self.top_line(cx).is_some_and(|top| line < top);
        let top = match self.room(window, cx) {
            Some(room) if !is_above => self.line_above(line, room.rows.saturating_sub(2), room, cx),
            _ => line,
        };
        self.scroll_to(top, cx);
    }

    fn scroll_to(&self, top: usize, cx: &mut Context<Self>) {
        let position = self.position(top);
        self.diff
            .update(cx, |diff, cx| diff.scroll_to_line(position, cx));
    }

    /// Brings the line that was gone to, or the card's, to where it is read well.
    fn settle(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(line) = self.landing
            && let Some(room) = self.room(window, cx)
        {
            self.landing = None;
            let line = line.clamp(1, self.lines(cx).max(1));
            self.scroll_to(self.line_above(line, room.rows / 4, room, cx), cx);
        }
    }

    fn settle_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = self.source().is_some();
        if is_shown && self.focus.is_focused(window) {
            self.focus_text(window, cx);
        }
        match self.card_here() {
            Some(card) => {
                let (line, rows) = (card.pick.line, rows_of(card));
                if !std::mem::take(&mut self.is_card_new) {
                    return;
                }
                if self.focus.contains_focused(window, cx) {
                    self.card_focus.focus(window, cx);
                }
                if !self.is_on_screen(line, rows, window, cx) {
                    self.landing = Some(line);
                }
            }
            None if self.card_focus.contains_focused(window, cx) => self.focus_text(window, cx),
            None => {}
        }
    }

    fn card_here(&self) -> Option<&CodeCard> {
        let path = &self.source()?.path;
        self.card.as_ref().filter(|card| card.pick.path == *path)
    }

    fn name_under(&self, hit: &DiffTextPosition) -> Option<ShownName> {
        self.has_names().then(|| ShownName::under(hit))?
    }

    fn ask_about(&self, name: &ShownName, uses: bool, cx: &mut Context<Self>) {
        let pick = NamePick {
            path: name.at.path().to_string(),
            side: Side::Modified,
            line: name.at.line(),
            name: name.words().to_owned(),
            bytes: name.bytes.clone(),
        };
        cx.emit(SourceEvent::Name(NameAsk::of(pick, uses)));
        cx.notify();
    }

    /// Whether the click asked about a name, so that it selects no line.
    fn click_text(
        &mut self,
        hit: &DiffTextPosition,
        click: &ClickEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let name = self.name_under(hit);
        self.names.click(name.clone());
        let Some(name) = name.filter(|_| click.modifiers().secondary(cx)) else {
            return false;
        };
        if click.click_count() == 1 {
            self.ask_about(&name, false, cx);
        }
        cx.notify();
        true
    }

    /// What Escape leaves, the innermost first.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.names.leave() {
            cx.notify();
        } else if self.card_here().is_some() {
            cx.emit(SourceEvent::Name(NameAsk::CloseCard));
        } else {
            cx.emit(SourceEvent::Back);
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (path, revision) = self.file();
        let full = path.to_owned();
        let quiet = |id: &'static str, words: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(words.clone())
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(words)
        };
        div()
            .id("proofread-source-header")
            .test_support()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap_x_2()
            .min_w_0()
            .min_h(proofread_theme::BAND)
            .px(proofread_theme::INSET_WITHIN)
            .bg(proofread_theme::look(cx).panel)
            .border_b_1()
            .border_color(theme.border)
            .text_size(proofread_theme::BODY)
            .child(
                Button::new("proofread-source-back")
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .icon(Icon::new(IconName::ChevronLeft))
                    .label("Back")
                    .accessibility_label("Back to where you were")
                    .when_some(proofread_keys::key_cap(&LeaveSource, cx), |button, key| {
                        button.child(div().ml_1().child(key))
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SourceEvent::Back))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w(proofread_theme::at_base(200.))
                    .when(!path.is_empty(), |file| {
                        file.child(
                            div()
                                .id("proofread-source-path")
                                .role(Role::Heading)
                                .test_support()
                                .aria_label(path.to_owned())
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .font_medium()
                                .tooltip(move |window, cx| {
                                    Tooltip::new(full.clone()).build(window, cx)
                                })
                                .child(path.to_owned()),
                        )
                    })
                    .when(!revision.is_empty(), |file| {
                        file.child(
                            quiet("proofread-source-revision", revision.to_owned())
                                .flex_shrink_0()
                                .max_w(relative(0.5)),
                        )
                    }),
            )
            .children(self.source().map(|source| {
                let words = source.standing.words().to_owned();
                quiet("proofread-source-standing", words).flex_shrink_0()
            }))
    }

    fn render_text(
        &self,
        source: &SourceText,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let page = cx.entity();
        let is_link = window.modifiers().secondary(cx);
        let mark = DiffLineRange::new(
            source.path.clone(),
            DiffSide::Modified,
            source.line,
            source.line,
        );
        let (selecting, hovering, clicking) = (page.clone(), page.clone(), page.clone());
        let diff = Diff::new(&self.diff)
            .border_0()
            .header_visible(false)
            .sticky_header(false)
            .change_indicator(DiffChangeIndicator::None)
            .change_background(false)
            .hunk_separator(DiffHunkSeparator::Simple)
            .soft_wrap(self.wrap)
            .decorations([
                DiffDecoration::new(mark).with_background(proofread_theme::look(cx).range_fill)
            ])
            .on_line_click(move |position, click, _, cx| {
                // The second click of a run selected the word under it.
                if click.click_count() == 1 {
                    let line = position.line();
                    selecting.update(cx, |page, cx| page.select_line(line, cx));
                }
            });
        let diff = if self.has_names() {
            diff.span_highlights(self.names.highlights(is_link, cx.theme()))
                .when(is_link && self.names.hovered().is_some(), |diff| {
                    diff.text_cursor(CursorStyle::PointingHand)
                })
                .on_text_hover(move |hit, modifiers, _, cx| {
                    let is_link = modifiers.secondary(cx);
                    hovering.update(cx, |page, cx| {
                        let name = hit.filter(|_| is_link).and_then(|hit| page.name_under(hit));
                        if page.names.hover(name) {
                            cx.notify();
                        }
                    });
                })
                .on_text_click(move |hit, click, _, cx| {
                    clicking.update(cx, |page, cx| page.click_text(hit, click, cx))
                })
        } else {
            diff
        };
        let Some(card) = self.card_here().cloned() else {
            return diff;
        };
        let focus = self.card_focus.clone();
        let ask: NameHandler = Rc::new(move |ask, _, cx| {
            page.update(cx, |_, cx| cx.emit(SourceEvent::Name(ask)));
        });
        diff.annotations([DiffAnnotation::line(
            ElementId::Name("proofread-source-code-card".into()),
            self.position(card.pick.line),
        )])
        .render_annotation(move |_, window, cx| code_card::render(&card, &focus, &ask, window, cx))
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let said = |id: &'static str, role: Role, words: &str| {
            div()
                .id(id)
                .role(role)
                .test_support()
                .aria_label(words.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
        };
        let notice = || {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .min_w_0()
                .p(proofread_theme::INSET)
                .text_size(proofread_theme::BODY)
        };
        match &self.stage {
            Stage::Empty => div().into_any_element(),
            Stage::Loading { .. } => {
                let words = "Reading the file\u{2026}";
                notice()
                    .child(
                        said("proofread-source-loading", Role::Status, words)
                            .text_color(cx.theme().muted_foreground)
                            .child(Spinner::new().xsmall())
                            .child(words),
                    )
                    .into_any_element()
            }
            Stage::Failed { problem, .. } => notice()
                .child(
                    said("proofread-source-problem", Role::Alert, problem)
                        .whitespace_normal()
                        .child(div().min_w_0().child(problem.clone())),
                )
                .child(
                    Button::new("proofread-source-retry")
                        .small()
                        .outline()
                        .label("Try again")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SourceEvent::Retry))),
                )
                .into_any_element(),
            Stage::Shown(source) => self.render_text(source, window, cx).into_any_element(),
        }
    }

    /// Around the diff, the keys that choose a name while one is being chosen.
    fn with_name_keys(&self, region: gpui_kit::Div, cx: &mut Context<Self>) -> gpui_kit::Div {
        let Some(words) = self.names.chosen_words() else {
            return region;
        };
        region
            .key_context(NAMES_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &PreviousName, _, cx| {
                this.names.step(false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NextName, _, cx| {
                this.names.step(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &LeaveNames, _, cx| {
                this.names.leave();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ChooseName, _, cx| {
                if let Some((name, uses)) = this.names.choose() {
                    this.ask_about(&name, uses, cx);
                }
            }))
            .child(
                div()
                    .id("proofread-source-chosen-name")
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
}

/// About how many rows of code a card is as high as, and its line with it.
fn rows_of(card: &CodeCard) -> usize {
    let within = match &card.state {
        CardState::Found { definitions, .. } if definitions.len() == 1 => {
            definitions[0].excerpt.len()
        }
        CardState::Found { definitions, .. } => definitions.len().min(12),
        // What is found next is higher.
        CardState::Working(_) => 12,
        _ => 0,
    };
    within + 7
}

impl Render for SourcePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle_keyboard(window, cx);
        self.settle(window, cx);
        if self.names.is_choosing() && !self.diff.read(cx).focus_handle(cx).is_focused(window) {
            self.names.leave();
        }
        let (path, revision) = self.file();
        let name = format!("{path} {revision}");
        let page = cx.entity();
        let body = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .on_prepaint(move |bounds, window, cx| {
                let waits = page.update(cx, |page, _| {
                    let is_resized = page.size.replace(bounds.size) != Some(bounds.size);
                    let is_new = std::mem::take(&mut page.is_new);
                    is_resized || is_new || page.landing.is_some()
                });
                if waits {
                    window.on_next_frame(move |_, cx| page.update(cx, |_, cx| cx.notify()));
                }
            })
            .map(|region| self.with_name_keys(region, cx))
            .child(self.render_body(window, cx));
        div()
            .id("proofread-source")
            .role(Role::Group)
            .test_support()
            .aria_label(name.trim_end().to_owned())
            .key_context(SOURCE_KEY_CONTEXT)
            .track_focus(&self.focus)
            // Where there is no name to ask about, the owner says why.
            .on_action(cx.listener(|this, _: &ShowDefinition, window, cx| {
                if !this.ask_of_name(false, window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ShowUses, window, cx| {
                if !this.ask_of_name(true, window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|_, _: &CloseCodeCard, _, cx| {
                cx.emit(SourceEvent::Name(NameAsk::CloseCard));
            }))
            .on_action(cx.listener(|this, _: &LeaveSource, _, cx| this.leave(cx)))
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_header(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests;
