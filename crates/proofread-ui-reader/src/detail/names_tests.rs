//! Names under real pointer and key input, in a drawn window.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::Root;
use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Bounds, KeyBinding, Modifiers, Pixels, Point, ScrollDelta, TestAppContext, VisualTestContext,
    point, px, size,
};
use proofread_comparison::{ChangedFile, Content, FileSide, SideFacts, Snapshot, SnapshotId};
use proofread_review::{ComparisonContext, FindingId, FindingTarget};

use super::*;
use crate::code_card::{CardState, CodeCard};
use crate::names::{NameAsk, NamePick};
use crate::{
    CODE_CARD_KEY_CONTEXT, ChooseName, CloseCodeCard, LeaveNames, NAMES_KEY_CONTEXT, NextName,
    PreviousName,
};

fn length(length: f32) -> Pixels {
    px(length) // house-lint: allow raw-px a test window has no design
}

const CODE: &str = "src/lib.rs";
const REMOVED: &str = "\tlet gone = before(one);";
const ADDED: &str = "\tlet added = after(two);";
const ADDED_AT: usize = 5;
const LONG_AT: usize = 7;
/// Set in further than before, and otherwise the same.
const MOVED_IN_AT: usize = 8;
const LAST: usize = 200;

fn code(changed: &str) -> Vec<String> {
    (1..=LAST)
        .map(|line| match line {
            ADDED_AT => changed.to_owned(),
            MOVED_IN_AT if changed == REMOVED => "  moved(inwards);".to_owned(),
            MOVED_IN_AT => "      moved(inwards);".to_owned(),
            LONG_AT => format!("{}last_of_all();", "some_words(); ".repeat(20)),
            _ => format!("    call_{line}(value);"),
        })
        .collect()
}

fn comparison(name: &str) -> Comparison {
    let side = |path: &str, text: String| {
        FileSide::present_with(path, Content::text(text), SideFacts::default())
    };
    let file = |path: &str, before: String, after: String| {
        ChangedFile::new(FileId::new(path), side(path, before), side(path, after))
    };
    let text = |lines: Vec<String>| lines.join("\n") + "\n";
    Comparison::new(
        ComparisonId::new(name),
        Snapshot::new(SnapshotId::new("before"), "before"),
        Snapshot::new(SnapshotId::new("after"), "after"),
        vec![
            file(CODE, text(code(REMOVED)), text(code(ADDED))),
            file("notes.txt", "old words\n".into(), "new words\n".into()),
        ],
    )
}

fn is_code(path: &str) -> bool {
    path.ends_with(".rs")
}

struct Stage<'a> {
    detail: Entity<ReviewDetail>,
    /// Something else in the window that can have the keyboard.
    beside: gpui_kit::FocusHandle,
    asks: Rc<RefCell<Vec<DetailAsk>>>,
    _subscription: Subscription,
    cx: &'a mut VisualTestContext,
}

struct Pane {
    detail: Entity<ReviewDetail>,
    beside: gpui_kit::FocusHandle,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().track_focus(&self.beside))
            .child(self.detail.clone())
    }
}

fn stage(cx: &mut TestAppContext) -> Stage<'_> {
    cx.update(|cx| {
        gpui_kit::component::init(cx);
        proofread_theme::install(cx);
        // The Kit binds the arrows in the diff's own context, which is the
        // deeper one.
        let names = format!("{NAMES_KEY_CONTEXT} > Diff");
        let names = Some(names.as_str());
        cx.bind_keys([
            KeyBinding::new("left", PreviousName, names),
            KeyBinding::new("right", NextName, names),
            KeyBinding::new("enter", ChooseName, names),
            KeyBinding::new("escape", LeaveNames, names),
            KeyBinding::new("escape", CloseCodeCard, Some(CODE_CARD_KEY_CONTEXT)),
        ]);
    });
    let tools =
        Arc::new(ComparisonTools::new().with(proofread_text_diff::TextComparisonTool::new()));
    let detail = cx.update(|cx| cx.new(|cx| ReviewDetail::new(tools, cx)));
    let asks: Rc<RefCell<Vec<DetailAsk>>> = Rc::default();
    let subscription = cx.update(|cx| {
        let seen = asks.clone();
        cx.subscribe(&detail, move |_, event: &DetailAsk, _| {
            seen.borrow_mut().push(event.clone());
        })
    });
    cx.update(|cx| {
        detail.update(cx, |detail, cx| {
            detail.set_names(Some(is_code), cx);
            detail.set_room_for_split(true);
            detail.show(&comparison("one"), cx);
            detail.choose_diff_layout(false, cx);
            detail.set_wrap(false, cx);
        });
    });
    let shown = detail.clone();
    let beside = cx.update(|cx| cx.focus_handle());
    let held = beside.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let pane = cx.new(|_| Pane {
            detail: shown,
            beside: held,
        });
        Root::new(pane, window, cx)
    });
    cx.simulate_resize(size(length(900.), length(500.)));
    let mut stage = Stage {
        detail,
        beside,
        asks,
        _subscription: subscription,
        cx,
    };
    stage.draw();
    stage
}

impl Stage<'_> {
    fn draw(&mut self) {
        for _ in 0..6 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| window.render_frame(cx));
        }
    }

    fn update(
        &mut self,
        change: impl FnOnce(&mut ReviewDetail, &mut Window, &mut Context<ReviewDetail>),
    ) {
        let detail = self.detail.clone();
        self.cx
            .update(|window, cx| detail.update(cx, |detail, cx| change(detail, window, cx)));
        self.draw();
    }

    fn rows(&mut self, text: &str) -> Vec<ElementSnapshot> {
        self.cx.update(|window, _| {
            { window.elements().into_iter() }
                .filter(|row| {
                    row.path().last() == Some(&"source".into()) && row.value() == Some(text)
                })
                .collect()
        })
    }

    /// The middle of a word of a line that is drawn once.
    fn word(&mut self, text: &str, word: &str) -> Point<Pixels> {
        let rows = self.rows(text);
        assert_eq!(rows.len(), 1, "{text:?} is drawn once");
        self.word_in(rows[0].bounds(), text, word)
    }

    fn word_in(&mut self, row: Bounds<Pixels>, text: &str, word: &str) -> Point<Pixels> {
        let start = text.find(word).expect("a word of the line");
        // The Kit draws a tab as four columns.
        let column = |bytes: usize| text[..bytes].replace('\t', "    ").chars().count();
        let middle = (column(start) + column(start + word.len())) as f32 / 2.;
        point(row.left() + self.advance() * middle, row.center().y)
    }

    fn advance(&mut self) -> Pixels {
        // Of a line whose row is as wide as its words.
        let (row, text) = self.plain_row(|_| true);
        row.size.width / text.len() as f32
    }

    fn plain_row(&mut self, is_there: impl Fn(Bounds<Pixels>) -> bool) -> (Bounds<Pixels>, String) {
        self.cx.update(|window, _| {
            { window.elements().into_iter() }
                .find_map(|row| {
                    let text = row.value().filter(|text| text.starts_with("    call_"))?;
                    is_there(row.bounds()).then(|| (row.bounds(), text.to_owned()))
                })
                .expect("a plain line is drawn there")
        })
    }

    fn hover(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_modifiers_change(modifiers);
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.draw();
    }

    fn click(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_modifiers_change(modifiers);
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.cx.simulate_click(at, modifiers);
        self.cx.simulate_modifiers_change(Modifiers::default());
        self.draw();
    }

    fn press(&mut self, key: &str) {
        self.cx.simulate_keystrokes(key);
        self.draw();
    }

    fn wheel(&mut self, down: f32) {
        self.cx.update(|window, cx| {
            let by = ScrollDelta::Pixels(point(length(0.), length(down)));
            window.scroll("diff-body", by, cx);
        });
        self.draw();
    }

    fn underlines(&mut self) -> Vec<Bounds<Pixels>> {
        self.cx.update(|window, _| {
            let scale = window.scale_factor();
            { window.painted_underlines().into_iter() }
                .map(|line| line.bounds.map(|side| length(side.0 / scale)))
                .collect()
        })
    }

    fn name_asks(&self) -> Vec<NameAsk> {
        (self.asks.borrow().iter())
            .filter_map(|ask| match &ask.event {
                DetailEvent::Name(ask) => Some(ask.clone()),
                _ => None,
            })
            .collect()
    }

    fn selected(&mut self) -> Option<LinePick> {
        self.detail
            .read_with(self.cx, |detail, cx| detail.selected_line(cx))
    }

    fn chosen(&mut self) -> Option<String> {
        self.cx.update(|window, _| {
            window
                .try_find("proofread-chosen-name")
                .and_then(|it| it.label().map(str::to_owned))
        })
    }

    fn diff_has_keyboard(&mut self) -> bool {
        let detail = self.detail.clone();
        self.cx.update(|window, cx| {
            let diff = detail.read(cx).diff.read(cx).focus_handle(cx);
            diff.is_focused(window)
        })
    }

    fn card_has_keyboard(&mut self) -> bool {
        let detail = self.detail.clone();
        self.cx
            .update(|window, cx| detail.read(cx).definition_focus().is_focused(window))
    }

    fn card(&mut self) -> Option<ElementSnapshot> {
        self.cx
            .update(|window, _| window.try_find("proofread-code-card"))
    }

    fn ask(&mut self, uses: bool) -> bool {
        let mut asked = false;
        self.update(|detail, window, cx| asked = detail.ask_of_name(uses, window, cx));
        asked
    }

    fn reveal(&mut self, path: &str, side: Side, line: usize) -> bool {
        let mut found = false;
        self.update(|detail, window, cx| found = detail.reveal_line(path, side, line, window, cx));
        found
    }
}

fn pick(side: Side, line: usize, text: &str, name: &str) -> NamePick {
    let start = text.find(name).expect("a name of the line");
    NamePick {
        path: CODE.to_owned(),
        side,
        line,
        bytes: start..start + name.len(),
        name: name.to_owned(),
    }
}

fn added(name: &str) -> NamePick {
    pick(Side::Modified, ADDED_AT, ADDED, name)
}

fn card_about(pick: NamePick) -> CodeCard {
    CodeCard {
        pick,
        state: CardState::Nothing,
    }
}

#[gpui_kit::test]
fn the_name_under_the_pointer_is_a_link_while_the_key_is_held(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let advance = stage.advance();
    let at = stage.word(ADDED, "after");
    stage.hover(at, Modifiers::default());
    assert_eq!(stage.underlines(), []);

    stage.hover(at, link_key());
    let underlines = stage.underlines();
    let [line] = underlines.as_slice() else {
        panic!("one name is underlined: {underlines:?}");
    };
    let half = advance * 2.5;
    assert!(
        (line.left() - (at.x - half)).abs() < length(1.),
        "{line:?} {at:?}"
    );
    assert!(
        (line.right() - (at.x + half)).abs() < length(1.),
        "{line:?} {at:?}"
    );

    let keyword = stage.word(ADDED, "let");
    stage.hover(keyword, link_key());
    assert_eq!(stage.underlines(), []);

    stage.hover(at, link_key());
    stage.hover(at, Modifiers::default());
    assert_eq!(stage.underlines(), []);
}

#[gpui_kit::test]
fn a_click_with_the_key_asks_about_the_name_and_selects_no_line(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let owner = proofread_review_id::branch_draft_key("repo", "refs/heads/main", "refs/heads/x");
    stage.update(|detail, _, cx| {
        detail.set_owner(Some(owner.clone()));
        cx.notify();
    });
    let at = stage.word(ADDED, "after");
    stage.click(at, link_key());
    assert_eq!(
        stage.name_asks(),
        [NameAsk::Definition(added("after"))],
        "the bytes count the tab as one"
    );
    assert_eq!(stage.asks.borrow().last().unwrap().review, Some(owner));
    assert_eq!(stage.selected(), None);
}

#[gpui_kit::test]
fn a_removed_line_is_asked_about_on_its_own_side_in_both_layouts(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let removed = NameAsk::Definition(pick(Side::Original, ADDED_AT, REMOVED, "before"));
    let at = stage.word(REMOVED, "before");
    stage.click(at, link_key());
    stage.update(|detail, _, cx| detail.choose_diff_layout(true, cx));
    let at = stage.word(REMOVED, "before");
    stage.click(at, link_key());
    let at = stage.word(ADDED, "after");
    stage.click(at, link_key());
    assert_eq!(
        stage.name_asks(),
        [
            removed.clone(),
            removed,
            NameAsk::Definition(added("after"))
        ]
    );

    let text = "    call_3(value);";
    let mut rows = stage.rows(text);
    rows.sort_by(|a, b| a.bounds().left().partial_cmp(&b.bounds().left()).unwrap());
    let at = stage.word_in(rows[0].bounds(), text, "call_3");
    stage.click(at, link_key());
    assert_eq!(
        stage.name_asks().last(),
        Some(&NameAsk::Definition(pick(
            Side::Original,
            3,
            text,
            "call_3"
        )))
    );
}

#[gpui_kit::test]
fn a_name_on_a_wrapped_row_is_the_one_under_the_pointer(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_wrap(true, cx));
    let text = code(ADDED)[LONG_AT - 1].clone();
    let row = stage.rows(&text)[0].bounds();
    let one = stage.rows("    call_3(value);")[0].bounds().size.height;
    assert!(row.size.height > one * 1.5, "the line takes several rows");
    stage.hover(
        point(row.left() + length(20.), row.bottom() - one / 2.),
        link_key(),
    );
    assert_eq!(stage.underlines().len(), 1);
    stage.click(
        point(row.left() + length(20.), row.bottom() - one / 2.),
        link_key(),
    );
    let asks = stage.name_asks();
    let [NameAsk::Definition(asked)] = asks.as_slice() else {
        panic!("one name is asked about: {asks:?}");
    };
    assert_eq!(asked.line, LONG_AT);
    assert!(asked.bytes.start > 40, "{asked:?} is not on the first row");
    assert_eq!(text[asked.bytes.clone()], asked.name);
}

#[gpui_kit::test]
fn a_name_beneath_the_pinned_header_is_not_pointed_at(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_context_lines(None, cx));
    stage.wheel(-905.);
    let bottom = stage.detail.read_with(stage.cx, |detail, _| {
        detail.scroll.pinned_to().expect("the header is pinned")
    });
    // Just clear of it they are names.
    let (row, text) = stage.plain_row(|row| row.top() >= bottom);
    let at = stage.word_in(row, &text, "value");
    stage.click(at, link_key());
    assert_eq!(stage.name_asks().len(), 1);

    // Its own button does not reach to its lower edge.
    for up in [10., 0.5] {
        let y = bottom - length(up);
        let (row, text) = stage.plain_row(|row| row.top() < y && row.bottom() > y);
        let at = point(stage.word_in(row, &text, "value").x, y);
        stage.hover(at, link_key());
        assert_eq!(stage.underlines(), [], "{up} above the edge");
    }
    let (row, text) = stage.plain_row(|row| row.top() < bottom && row.bottom() > bottom);
    let at = stage.word_in(row, &text, "value");
    stage.click(point(at.x, bottom - length(0.5)), link_key());
    assert_eq!(stage.name_asks().len(), 1);
}

#[gpui_kit::test]
fn a_name_is_asked_about_beside_the_card_of_a_finding(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| {
        let comparison = comparison("one");
        let target = FindingTarget::line(&comparison, &FileId::new(CODE), Side::Modified, ADDED_AT)
            .expect("a line of the file");
        let against = ComparisonContext::new(&comparison, "aaaaaaaaaa", "bbbbbbbbbb");
        let finding = Finding::restore(FindingId::new("one"), "Why?", against, target);
        detail.set_findings(Some(vec![finding.expect("a finding")]), cx);
    });
    let at = stage.word(ADDED, "after");
    stage.click(at, link_key());
    assert_eq!(stage.name_asks(), [NameAsk::Definition(added("after"))]);
    assert_eq!(stage.selected(), None);

    stage.click(at, Modifiers::default());
    assert_eq!(stage.name_asks().len(), 1);
    assert_eq!(
        stage.selected(),
        Some(LinePick::one(CODE, Side::Modified, ADDED_AT)),
        "a plain click still selects the line"
    );
    assert!(stage.ask(true));
    assert_eq!(
        stage.name_asks().last(),
        Some(&NameAsk::Uses(added("after"))),
        "and leaves its name at hand"
    );
}

#[gpui_kit::test]
fn files_without_a_language_have_no_names(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    assert!(stage.reveal("notes.txt", Side::Modified, 1));
    let at = stage.word("new words", "words");
    stage.click(at, link_key());
    assert!(!stage.ask(false));
    assert_eq!(stage.name_asks(), []);

    assert!(stage.reveal(CODE, Side::Modified, ADDED_AT));
    stage.update(|detail, _, cx| detail.set_names(None, cx));
    let at = stage.word(ADDED, "after");
    stage.hover(at, link_key());
    assert_eq!(stage.underlines(), []);
    stage.click(at, link_key());
    assert!(!stage.ask(false));
    assert_eq!(stage.name_asks(), []);
}

#[gpui_kit::test]
fn the_keyboard_chooses_among_the_names_of_the_line(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    assert!(stage.reveal(CODE, Side::Modified, ADDED_AT));
    assert!(stage.ask(false));
    assert_eq!(
        stage.chosen().as_deref(),
        Some("added, name 1 of 3 on the line")
    );
    assert_eq!(stage.underlines().len(), 1);
    assert_eq!(stage.name_asks(), []);

    stage.press("left");
    assert!(stage.chosen().unwrap().starts_with("added,"));
    for _ in 0..4 {
        stage.press("right");
    }
    assert!(stage.chosen().unwrap().starts_with("two, name 3"));
    stage.press("left");
    stage.press("enter");
    assert_eq!(stage.name_asks(), [NameAsk::Definition(added("after"))]);
    assert_eq!(stage.chosen(), None);

    assert!(stage.ask(true), "the name asked about is at hand");
    assert_eq!(
        stage.name_asks().last(),
        Some(&NameAsk::Uses(added("after")))
    );
}

#[gpui_kit::test]
fn choosing_begins_at_the_change_and_ends_with_escape_a_move_or_a_click(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    assert!(stage.ask(true));
    assert!(stage.chosen().is_some());
    assert_eq!(stage.selected().map(|line| line.line), Some(ADDED_AT));
    stage.press("escape");
    assert_eq!(stage.chosen(), None);
    assert!(stage.diff_has_keyboard());

    assert!(stage.ask(true));
    stage.update(|detail, window, cx| {
        detail.move_selected_line(1, false, window, cx);
    });
    assert_eq!(stage.chosen(), None);

    assert!(stage.ask(true));
    assert!(stage.chosen().is_some());
    let at = stage.word(ADDED, "added");
    stage.click(at, Modifiers::default());
    assert_eq!(stage.chosen(), None);
    assert_eq!(stage.name_asks(), []);

    assert!(stage.ask(false));
    assert_eq!(stage.name_asks(), [NameAsk::Definition(added("added"))]);
    stage.update(|detail, _, cx| detail.show(&comparison("two"), cx));
    assert!(stage.ask(false));
    assert!(
        stage.chosen().is_some(),
        "nothing is at hand in other files"
    );
}

#[gpui_kit::test]
fn a_card_takes_the_keyboard_and_gives_it_back(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    for (split, single) in [(false, false), (true, false), (true, true), (false, true)] {
        stage.update(|detail, _, cx| {
            detail.choose_diff_layout(split, cx);
            detail.choose_files_view(single, cx);
        });
        let at = stage.word(ADDED, "after");
        stage.click(at, link_key());
        stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(added("after"))), cx));
        let card = stage.card().expect("the card is drawn").bounds();
        let line = stage.rows(ADDED)[0].bounds();
        assert!(card.top() >= line.bottom(), "{card:?} is under {line:?}");
        assert!(stage.card_has_keyboard(), "{split} {single}");

        stage.press("escape");
        assert_eq!(stage.name_asks().last(), Some(&NameAsk::CloseCard));
        assert!(stage.card().is_none());
        assert!(stage.diff_has_keyboard(), "{split} {single}");
    }
}

#[gpui_kit::test]
fn a_card_that_scrolls_away_stays_open_and_leaves_the_keyboard_be(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(added("after"))), cx));
    assert!(stage.card_has_keyboard());
    assert!(stage.reveal(CODE, Side::Modified, 100));
    assert!(stage.card().is_none(), "its line is not drawn");
    assert!(stage.diff_has_keyboard());
    assert!(stage.reveal(CODE, Side::Modified, ADDED_AT));
    assert!(stage.card().is_some());
    assert!(stage.diff_has_keyboard(), "it does not take it again");

    // Taken away by the window, it leaves a keyboard that was not in it alone.
    stage.update(|detail, _, cx| detail.set_code_card(None, cx));
    assert!(stage.card().is_none());
    assert!(stage.diff_has_keyboard());
}

#[gpui_kit::test]
fn a_card_that_is_scrolled_back_to_leaves_the_keyboard_where_it_went(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_context_lines(None, cx));
    stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(added("after"))), cx));
    assert!(stage.card_has_keyboard());
    stage.wheel(-3000.);
    assert!(stage.card().is_none(), "its line is not drawn");
    assert!(stage.diff_has_keyboard());

    let beside = stage.beside.clone();
    stage.cx.update(|window, cx| beside.focus(window, cx));
    stage.wheel(3000.);
    assert!(stage.card().is_some());
    assert!(stage.cx.update(|window, _| beside.is_focused(window)));
}

#[gpui_kit::test]
fn a_card_on_a_line_that_is_not_drawn_comes_into_view(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let text = "    call_150(value);";
    let about = pick(Side::Modified, 150, text, "call_150");
    stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(about)), cx));
    stage.draw();
    assert!(stage.card().is_some());
    assert!(stage.card_has_keyboard());
}

#[gpui_kit::test]
fn a_line_past_what_the_diff_holds_is_gone_to(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_context_lines(Some(3), cx));
    let held = |stage: &mut Stage<'_>, line: usize| {
        stage.detail.read_with(stage.cx, |detail, _| {
            let file = detail.shown_at(CODE).expect("the file is on show");
            { file.lines.iter() }.any(|held| held.on(Side::Modified) == Some(line))
        })
    };
    assert!(!held(&mut stage, 150));
    let elsewhere = stage.word(ADDED, "after");
    stage.click(elsewhere, Modifiers::default());
    assert!(stage.reveal(CODE, Side::Modified, 150));
    assert!(held(&mut stage, 150));
    let row = stage.rows("    call_150(value);")[0].bounds();
    assert!(row.top() > length(0.) && row.bottom() < length(500.));
    assert_eq!(
        stage.selected(),
        Some(LinePick::one(CODE, Side::Modified, 150))
    );
    assert_eq!(
        stage
            .detail
            .read_with(stage.cx, |detail, cx| detail.place_at_hand(cx)),
        Some((CODE.to_owned(), Side::Modified, 150))
    );

    assert!(!stage.reveal(CODE, Side::Modified, LAST + 1));
    assert!(!stage.reveal(CODE, Side::Modified, 0));
    assert!(!stage.reveal("src/other.rs", Side::Modified, 1));
}

#[gpui_kit::test]
fn a_line_in_a_collapsed_file_is_gone_to(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.scroll.collapse(CODE, true, cx));
    assert!(stage.rows(ADDED).is_empty());
    assert!(stage.reveal(CODE, Side::Original, ADDED_AT));
    let row = stage.rows(REMOVED)[0].bounds();
    let bottom = stage
        .detail
        .read_with(stage.cx, |detail, _| detail.scroll.pinned_to());
    assert!(bottom.is_none_or(|bottom| row.top() >= bottom - length(2.)));
    assert_eq!(
        stage.selected(),
        Some(LinePick::one(CODE, Side::Original, ADDED_AT))
    );
}

#[gpui_kit::test]
fn a_reviewer_who_moved_on_is_not_taken_to_the_line(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_context_lines(Some(3), cx));
    let detail = stage.detail.clone();
    stage.cx.update(|window, cx| {
        detail.update(cx, |detail, cx| {
            assert!(detail.reveal_line(CODE, Side::Modified, 150, window, cx));
            detail.select_current_line(window, cx);
        });
    });
    stage.draw();
    assert_eq!(stage.selected().map(|line| line.line), Some(ADDED_AT));
}

#[gpui_kit::test]
fn a_name_on_a_line_that_was_only_moved_in_is_where_the_file_has_it(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| {
        detail.choose_diff_layout(true, cx);
        detail.choose_whitespace(true, cx);
    });
    let shown = "      moved(inwards);";
    let mut rows = stage.rows(shown);
    rows.sort_by(|a, b| a.bounds().left().partial_cmp(&b.bounds().left()).unwrap());
    assert_eq!(rows.len(), 2, "both sides are worded as the new one");
    for row in rows {
        let at = stage.word_in(row.bounds(), shown, "inwards");
        stage.click(at, link_key());
    }
    assert_eq!(
        stage.name_asks(),
        [
            (Side::Original, "  moved(inwards);"),
            (Side::Modified, shown)
        ]
        .map(|(side, text)| NameAsk::Definition(pick(side, MOVED_IN_AT, text, "inwards")))
    );
}

#[gpui_kit::test]
fn a_card_and_a_composer_share_a_line(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let input = stage.cx.update(|window, cx| {
        cx.new(|cx| gpui_kit::component::input::TextareaState::new(window, cx))
    });
    let view = ComposerView {
        input: input.clone(),
        heading: "New finding".to_owned(),
        site: Site::Line(LinePick::one(CODE, Side::Modified, ADDED_AT)),
        switch: None,
        place: None,
        suggestion: None,
        suggestable: 1,
        problem: None,
        waiting: Vec::new(),
    };
    let writes = |stage: &mut Stage<'_>| {
        let input = input.clone();
        stage
            .cx
            .update(|window, cx| input.read(cx).focus_handle(cx).is_focused(window))
    };
    stage.update(|detail, _, cx| {
        detail.set_findings(Some(Vec::new()), cx);
        detail.set_composer(Some(view), cx);
    });
    stage.update(|detail, _, _| detail.expect_keyboard_in_composer());
    stage.cx.update(|window, cx| {
        input.read(cx).focus_handle(cx).focus(window, cx);
    });
    stage.draw();
    assert!(writes(&mut stage));

    stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(added("after"))), cx));
    let is_there = |stage: &mut Stage<'_>| {
        stage
            .cx
            .update(|window, _| window.try_find("proofread-composer").is_some())
    };
    assert!(stage.card().is_some() && is_there(&mut stage));
    assert!(stage.card_has_keyboard());

    stage.cx.update(|window, cx| {
        input.read(cx).focus_handle(cx).focus(window, cx);
    });
    stage.update(|detail, _, cx| {
        let mut card = card_about(added("after"));
        card.state = CardState::Working("Reading…".to_owned());
        detail.set_code_card(Some(card), cx);
    });
    assert!(writes(&mut stage), "what the card learns takes no keyboard");
    stage.update(|detail, _, cx| detail.set_code_card(None, cx));
    assert!(writes(&mut stage));
    assert!(is_there(&mut stage));
}

#[gpui_kit::test]
fn a_card_the_window_takes_away_leaves_its_keyboard_to_the_diff(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.update(|detail, _, cx| detail.set_code_card(Some(card_about(added("after"))), cx));
    assert!(stage.card_has_keyboard());
    stage.update(|detail, _, cx| detail.set_code_card(None, cx));
    assert!(stage.diff_has_keyboard());
}

/// The key held to make a name a link: Cmd on macOS, Ctrl elsewhere.
fn link_key() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::command()
    } else {
        Modifiers::control()
    }
}
