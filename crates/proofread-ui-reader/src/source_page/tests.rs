use std::cell::RefCell;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{KeyBinding, Modifiers, Point, TestAppContext, VisualTestContext, point, px, size};
use proofread_comparison::Side;

use super::*;
use crate::code_card::CardDefinition;

/// A place or a size in the test's window.
fn at(length: f32) -> Pixels {
    px(length) // house-lint: allow raw-px a test window has no design
}

struct Stage<'a> {
    page: Entity<SourcePage>,
    heard: Rc<RefCell<Vec<SourceEvent>>>,
    _subscription: Subscription,
    cx: &'a mut VisualTestContext,
}

fn stage(cx: &mut TestAppContext) -> Stage<'_> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        proofread_theme::install(cx);
        let names = format!("{NAMES_KEY_CONTEXT} > Diff");
        let (page, names) = (Some(SOURCE_KEY_CONTEXT), Some(names.as_str()));
        cx.bind_keys([
            KeyBinding::new("escape", LeaveSource, page),
            KeyBinding::new("d", ShowDefinition, page),
            KeyBinding::new("shift-d", ShowUses, page),
            KeyBinding::new("left", PreviousName, names),
            KeyBinding::new("right", NextName, names),
            KeyBinding::new("enter", ChooseName, names),
            KeyBinding::new("escape", LeaveNames, names),
        ]);
    });
    let (page, cx) = cx.add_window_view(SourcePage::new);
    cx.simulate_resize(size(at(900.), at(600.)));
    let heard = Rc::<RefCell<Vec<SourceEvent>>>::default();
    let subscription = cx.update({
        let heard = heard.clone();
        |_, cx| {
            cx.subscribe(&page, move |_, event: &SourceEvent, _| {
                heard.borrow_mut().push(event.clone());
            })
        }
    });
    page.update(cx, |page, cx| {
        page.set_names(Some(|path| path.ends_with(".rs")), cx);
    });
    let mut stage = Stage {
        page,
        heard,
        _subscription: subscription,
        cx,
    };
    stage
        .cx
        .update(|window, cx| stage.page.read(cx).focus.clone().focus(window, cx));
    stage.draw();
    stage
}

fn text(lines: usize) -> Arc<str> {
    (1..=lines)
        .map(|line| format!("    let total_{line} = sum(first, second);\n"))
        .collect::<String>()
        .into()
}

fn source(line: usize) -> SourceText {
    SourceText {
        path: "src/sums.rs".to_owned(),
        text: text(400),
        line,
        standing: SourceStanding::Unchanged,
    }
}

fn card(line: usize, state: CardState) -> CodeCard {
    let start = format!("    let total_{line} = ").len();
    CodeCard {
        pick: NamePick {
            path: "src/sums.rs".to_owned(),
            side: Side::Modified,
            line,
            bytes: start..start + 3,
            name: "sum".to_owned(),
        },
        state,
    }
}

impl Stage<'_> {
    fn draw(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| window.render_frame(cx));
        }
    }

    fn page(&mut self, change: impl FnOnce(&mut SourcePage, &mut Context<SourcePage>)) {
        self.page.update(self.cx, change);
        self.draw();
    }

    fn press(&mut self, key: &str) {
        self.cx.simulate_keystrokes(key);
        self.draw();
    }

    fn click(&mut self, id: &'static str) {
        self.cx.update(|window, cx| window.click(id, cx));
        self.draw();
    }

    fn label(&mut self, id: &'static str) -> Option<String> {
        self.cx.update(|window, _| {
            window
                .try_find(id)
                .and_then(|found| found.label().map(str::to_owned))
        })
    }

    fn heard(&mut self) -> Vec<SourceEvent> {
        std::mem::take(&mut *self.heard.borrow_mut())
    }

    fn top(&mut self) -> usize {
        self.page
            .read_with(self.cx, |page, cx| page.top_line(cx))
            .unwrap()
    }

    fn selected(&mut self) -> Option<(usize, usize)> {
        self.page.read_with(self.cx, |page, cx| {
            let range = page.diff.read(cx).selected_lines()?;
            Some((range.start(), range.end()))
        })
    }

    /// Where a name of a line is drawn, found by the pointer.
    fn find(&mut self, line: usize, name: &str) -> Point<Pixels> {
        let start = format!("    let total_{line} ");
        let row = self.cx.update(|window, _| {
            window
                .find_all("source")
                .into_iter()
                .find(|row| row.value().is_some_and(|text| text.starts_with(&start)))
                .expect("the line is on screen")
                .bounds()
        });
        let mut pointer = point(row.left(), row.center().y);
        while pointer.x < row.right() {
            self.cx.simulate_mouse_move(pointer, None, link_key());
            let is_on = self.page.read_with(self.cx, |page, _| {
                page.names
                    .hovered()
                    .is_some_and(|held| held.words() == name)
            });
            if is_on {
                return pointer;
            }
            pointer.x += at(2.);
        }
        panic!("{name} is not on line {line}");
    }
}

#[gpui_kit::test]
fn a_file_is_shown_with_its_line_in_the_upper_third(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(200), cx));
    assert_eq!(
        stage.label("proofread-source-path").as_deref(),
        Some("src/sums.rs")
    );
    assert_eq!(
        stage.label("proofread-source-standing").as_deref(),
        Some("Not changed in this review")
    );
    let top = stage.top();
    assert!((185..198).contains(&top), "{top}");
    let y = stage.find(200, "sum").y;
    assert!(y > at(60.) && y < at(230.), "{y}");

    stage.page(|page, cx| page.show(source(1), cx));
    assert_eq!(stage.top(), 1);
    stage.page(|page, cx| page.show(source(9_000), cx));
    stage.find(400, "sum");
}

#[gpui_kit::test]
fn a_file_of_a_dependency_is_said_to_be_outside(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| {
        page.show(
            SourceText {
                standing: SourceStanding::Outside,
                ..source(3)
            },
            cx,
        );
    });
    assert_eq!(
        stage.label("proofread-source-standing").as_deref(),
        Some("Outside this repository")
    );
}

#[gpui_kit::test]
fn a_text_on_its_way_and_one_that_failed_keep_the_path(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show_loading("src/sums.rs", cx));
    assert_eq!(
        stage.label("proofread-source-loading").as_deref(),
        Some("Reading the file…")
    );
    stage.press("escape");
    stage.page(|page, cx| page.show_problem("The commit is no longer in the repository.", cx));
    assert_eq!(
        stage.label("proofread-source-path").as_deref(),
        Some("src/sums.rs")
    );
    assert_eq!(
        stage.label("proofread-source-problem").as_deref(),
        Some("The commit is no longer in the repository.")
    );
    stage.click("proofread-source-retry");
    assert_eq!(stage.heard(), [SourceEvent::Leave, SourceEvent::Retry]);
}

#[gpui_kit::test]
fn a_line_that_is_in_the_diff_is_offered_to_be_shown_there(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    let button = "proofread-source-to-diff";
    stage.page(|page, cx| page.show(source(3), cx));
    assert_eq!(stage.label(button), None);
    stage.page(|page, cx| page.set_to_diff(true, Some(&LeaveSource), cx));
    stage.click(button);
    assert_eq!(stage.heard(), [SourceEvent::ShowInDiff]);
    stage.page(SourcePage::clear);
    assert_eq!(stage.label(button), None, "there is no line");
}

#[gpui_kit::test]
fn a_name_is_asked_about_with_a_click_and_a_plain_click_selects_the_line(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(1), cx));
    let at = stage.find(3, "sum");
    stage.cx.simulate_click(at, link_key());
    stage.draw();
    let sum = card(3, CardState::Nothing).pick;
    assert_eq!(
        stage.heard(),
        [SourceEvent::Name(NameAsk::Definition(sum.clone()))]
    );
    assert_eq!(stage.selected(), None);

    stage.cx.simulate_click(at, Modifiers::default());
    stage.draw();
    assert_eq!(stage.heard(), []);
    assert_eq!(stage.selected(), Some((3, 3)));
    stage.press("shift-d");
    assert_eq!(stage.heard(), [SourceEvent::Name(NameAsk::Uses(sum))]);
}

#[gpui_kit::test]
fn a_name_is_chosen_on_the_line_with_the_keyboard(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(200), cx));
    stage.press("d");
    assert_eq!(
        stage.label("proofread-source-chosen-name").as_deref(),
        Some("total_200, name 1 of 4 on the line")
    );
    stage.press("escape");
    assert_eq!(stage.label("proofread-source-chosen-name"), None);
    assert_eq!(stage.heard(), [], "escape left the names and not the page");
    stage.press("d");
    stage.press("right");
    stage.press("enter");
    let events = stage.heard();
    assert!(
        matches!(&events[..], [SourceEvent::Name(NameAsk::Definition(name))]
            if name.name == "sum" && name.line == 200),
        "{events:?}"
    );
    stage.press("escape");
    assert_eq!(stage.heard(), [SourceEvent::Leave]);
}

#[gpui_kit::test]
fn names_of_a_language_without_a_server_are_plain_text(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| {
        page.show(
            SourceText {
                path: "notes.txt".to_owned(),
                ..source(3)
            },
            cx,
        );
    });
    stage.press("d");
    assert_eq!(stage.label("proofread-source-chosen-name"), None);
    assert_eq!(stage.heard(), []);
}

#[gpui_kit::test]
fn the_card_takes_the_keyboard_and_gives_it_back(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(200), cx));
    let last_on_screen = stage.top() + 24;
    let working = CardState::Working("Indexing Rust…".to_owned());
    stage.page(|page, cx| page.set_code_card(Some(card(last_on_screen, working)), cx));
    assert_eq!(
        stage.label("proofread-code-card-status").as_deref(),
        Some("Indexing Rust…")
    );
    let bottom = |stage: &mut Stage<'_>| {
        stage
            .cx
            .update(|window, _| window.find("proofread-code-card").bounds().bottom())
    };
    assert!(bottom(&mut stage) < at(600.));

    let found = CardState::Found {
        definitions: vec![CardDefinition {
            path: "src/lib.rs".to_owned(),
            line: 3,
            revision: None,
            is_changed_here: false,
            first_line: 1,
            excerpt: vec!["fn sum() {}".to_owned(); 12],
        }],
        chosen: None,
        notes: Vec::new(),
    };
    stage.page(|page, cx| page.set_code_card(Some(card(last_on_screen, found)), cx));
    assert!(bottom(&mut stage) < at(600.));
    stage.press("enter");
    assert_eq!(stage.heard(), [SourceEvent::Name(NameAsk::GoTo)]);
    stage.press("escape");
    assert_eq!(stage.heard(), [SourceEvent::Name(NameAsk::CloseCard)]);
    stage.page(|page, cx| page.set_code_card(None, cx));
    stage.press("escape");
    assert_eq!(stage.heard(), [SourceEvent::Leave]);
}

#[gpui_kit::test]
fn a_card_scrolled_out_of_view_leaves_the_keyboard_with_the_text(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(1), cx));
    stage.page(|page, cx| page.set_code_card(Some(card(3, CardState::Nothing)), cx));
    let has_card = |stage: &mut Stage<'_>| {
        let page = stage.page.clone();
        stage
            .cx
            .update(|window, cx| page.read(cx).card_focus.is_focused(window))
    };
    assert!(has_card(&mut stage));
    stage.page(|page, cx| page.scroll_to(300, cx));
    assert!(!has_card(&mut stage));
    stage.press("escape");
    assert_eq!(stage.heard(), [SourceEvent::Name(NameAsk::CloseCard)]);
}

#[gpui_kit::test]
fn the_selected_line_moves_and_stays_on_screen(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.page(|page, cx| page.show(source(200), cx));
    let step = |stage: &mut Stage<'_>, delta, extend| {
        let page = stage.page.clone();
        stage.cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.move_selected_line(delta, extend, window, cx)
            });
        });
        stage.draw();
    };
    step(&mut stage, 1, false);
    assert_eq!(stage.selected(), Some((200, 200)));
    step(&mut stage, 1, false);
    step(&mut stage, 1, true);
    assert_eq!(stage.selected(), Some((201, 202)));
    step(&mut stage, 60, false);
    stage.find(262, "sum");
    step(&mut stage, -100, false);
    stage.find(162, "sum");
    step(&mut stage, 9_000, false);
    assert_eq!(stage.selected(), Some((400, 400)));
}

#[gpui_kit::test]
fn long_paths_and_lines_do_not_widen_the_page(cx: &mut TestAppContext) {
    let mut stage = stage(cx);
    stage.cx.simulate_resize(size(at(420.), at(600.)));
    let long: Arc<str> = format!("{}\nlet x = 1;\n", "x + ".repeat(4_000)).into();
    for wrap in [true, false] {
        stage.page(|page, cx| {
            page.set_wrap(wrap, cx);
            page.set_to_diff(true, Some(&LeaveSource), cx);
            page.show(
                SourceText {
                    path: format!("{}sums.rs", "folder/".repeat(60)),
                    text: long.clone(),
                    line: 2,
                    standing: SourceStanding::Unchanged,
                },
                cx,
            );
        });
        let page = stage
            .cx
            .update(|window, _| window.find("proofread-source").bounds());
        assert_eq!(page.size.width, at(420.));
        for id in [
            "proofread-source-header",
            "proofread-source-to-diff",
            "proofread-source-path",
            "proofread-source-standing",
        ] {
            let part = stage.cx.update(|window, _| window.find(id).bounds());
            assert!(part.right() <= page.right(), "{id}: {part:?}");
            assert!(part.size.width > at(20.), "{id}: {part:?}");
        }
    }
}

/// The key held to make a name a link: Cmd on macOS, Ctrl elsewhere.
fn link_key() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::command()
    } else {
        Modifiers::control()
    }
}
