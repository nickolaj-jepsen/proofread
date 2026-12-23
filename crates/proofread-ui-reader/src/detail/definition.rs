//! The card about a name, under its line.

use super::*;
use crate::CloseCodeCard;
use crate::code_card::{self, CodeCard, NameHandler};
use crate::names::NameAsk;
use gpui_kit::component::WindowExt as _;

const CARD: &str = "proofread-code-card-place";

/// Drawn frames in which the card can come into view by itself. The diff draws
/// it a frame after it learns of it.
const FRAMES_TO_COME: u8 = 3;

pub(super) struct Definition {
    card: Option<CodeCard>,
    focus: gpui_kit::FocusHandle,
    drawn: Drawn,
    /// How many are left of [`FRAMES_TO_COME`].
    coming: u8,
}

impl Definition {
    pub(super) fn new(focus: gpui_kit::FocusHandle) -> Self {
        Self {
            card: None,
            focus,
            drawn: Drawn::default(),
            coming: 0,
        }
    }

    pub(super) fn forget(&mut self) {
        self.card = None;
        self.coming = 0;
    }

    pub(super) fn line(&self) -> Option<(String, Side, usize)> {
        let pick = &self.card.as_ref()?.pick;
        Some((pick.path.clone(), pick.side, pick.line))
    }

    fn position(&self) -> Option<DiffLinePosition> {
        let (path, side, line) = self.line()?;
        Some(DiffLinePosition::new(path, diff_side(side), line))
    }

    pub(super) fn annotation(&self) -> Option<DiffAnnotation> {
        Some(DiffAnnotation::line(card_id(), self.position()?))
    }
}

fn card_id() -> ElementId {
    ElementId::Name(CARD.into())
}

/// What the diff draws of the card.
pub(super) struct InDiff {
    card: CodeCard,
    focus: gpui_kit::FocusHandle,
    ask: NameHandler,
    sentinels: scroll::Sentinels,
}

impl InDiff {
    pub(super) fn is_at(&self, annotation: &DiffAnnotation) -> bool {
        annotation.id() == &card_id()
    }

    pub(super) fn render(&self, window: &mut Window, cx: &mut App) -> gpui_kit::AnyElement {
        let close = self.ask.clone();
        div()
            .id(card_id())
            .relative()
            .on_action(move |_: &CloseCodeCard, window, cx| close(NameAsk::CloseCard, window, cx))
            .child(self.sentinels.card_sentinel())
            .child(code_card::render(
                &self.card,
                &self.focus,
                &self.ask,
                window,
                cx,
            ))
            .into_any_element()
    }
}

impl ReviewDetail {
    /// Draws the card under the line of its name. A card about another name
    /// than the last one takes the keyboard and comes into view. Another
    /// comparison closes it.
    pub fn set_code_card(&mut self, card: Option<CodeCard>, cx: &mut Context<Self>) {
        if self.definition.card == card {
            return;
        }
        let about = |card: &Option<CodeCard>| card.as_ref().map(|card| card.pick.clone());
        let is_new = card.is_some() && about(&self.definition.card) != about(&card);
        self.definition.card = card;
        let drawn = &mut self.definition.drawn;
        if is_new {
            *drawn = Drawn {
                drawn: false,
                held: true,
            };
            self.definition.coming = FRAMES_TO_COME;
        }
        // What it was waiting for can be taller than the words in its place.
        if self.definition.card.is_some() && drawn.held {
            self.scroll.want(scroll::Wanted::Card);
        }
        self.keep_lines_in_use_drawn(cx);
        cx.notify();
    }

    pub fn code_card(&self) -> Option<&CodeCard> {
        self.definition.card.as_ref()
    }

    #[cfg(test)]
    pub(super) fn definition_focus(&self) -> gpui_kit::FocusHandle {
        self.definition.focus.clone()
    }

    pub(super) fn code_card_in_diff(&self, detail: &Entity<Self>) -> Option<InDiff> {
        let (detail, owner) = (detail.clone(), self.owner.clone());
        Some(InDiff {
            card: self.definition.card.clone()?,
            focus: self.definition.focus.clone(),
            sentinels: self.scroll.sentinels(),
            ask: std::rc::Rc::new(move |ask, window, cx| {
                let owner = owner.clone();
                detail.update(cx, |this, cx| {
                    if ask == NameAsk::CloseCard && this.drawn_for(owner.as_ref()) {
                        this.definition.forget();
                        this.focus_diff(window, cx);
                        cx.notify();
                    }
                    cx.emit(DetailAsk {
                        review: owner,
                        event: DetailEvent::Name(ask),
                    });
                });
            }),
        })
    }

    /// As [`Self::keep_composer_focus`]; and the keyboard of a card that was
    /// closed goes back to the diff.
    pub(super) fn keep_card_focus(
        &mut self,
        is_drawn: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let focus = self.definition.focus.clone();
        let has_keyboard = |window: &Window, cx: &App| {
            focus.is_focused(window) || focus.contains_focused(window, cx)
        };
        let before = self.definition.drawn;
        if self.definition.card.is_none() {
            self.definition.drawn = Drawn::default();
            if before.held && (window.focused(cx).is_none() || has_keyboard(window, cx)) {
                self.focus_diff(window, cx);
            }
            return;
        }
        if !is_drawn {
            // A new card still waits for its first frame. One that scrolled
            // away does not take the keyboard when it is scrolled back to.
            if before.drawn {
                self.definition.drawn = Drawn::default();
                if has_keyboard(window, cx) || (before.held && window.focused(cx).is_none()) {
                    self.focus_diff(window, cx);
                }
            }
            return;
        }
        if !before.drawn && before.held {
            focus.focus(window, cx);
        }
        self.definition.drawn = Drawn {
            drawn: true,
            held: has_keyboard(window, cx),
        };
    }

    pub(super) fn bring_card_into_view(&mut self, is_drawn: bool, cx: &mut Context<Self>) {
        // Its line can be past what the diff holds so far.
        if self.definition.coming == 0 || self.widening.is_some() {
            return;
        }
        self.definition.coming -= 1;
        if is_drawn {
            self.definition.coming = 0;
        } else if self.definition.coming > 0 {
            Self::notify_after_the_draw(cx);
        } else if let Some(line) = self.definition.position() {
            self.go_to_line(line, cx);
        }
    }
}
