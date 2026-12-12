//! Forge thread cards in the diff: which thread hangs where, what the keyboard
//! does when it moves into one, and the reply field under one.
//!
//! A line thread is drawn under its line and a file thread under its file's
//! header, both as the diff's own annotations, which the diff re-reads every
//! frame: a reply opening or a thread arriving never hands the diff its files
//! again. A collapsed (Reviewed) file draws none and its header counts them. A
//! thread with no place in the review as pinned has no card here: the Threads
//! tab lists it and draws its card there.

use super::*;
use proofread_clock::Clock;
use proofread_ui_discussion::thread_card::{self, Card, Handlers};

/// The identity of a thread's card in the diff.
pub(super) fn card_id(id: &ThreadId) -> ElementId {
    ElementId::Name(format!("proofread-thread/{}", id.as_str()).into())
}

/// What a card's controls ask the workspace for, as events of the detail,
/// asking in the name of `owner`: the review whose drawing made the card.
pub fn handlers(detail: &Entity<ReviewDetail>, owner: Option<ReviewKey>) -> Handlers {
    let by_thread = |make: fn(ThreadId) -> DetailEvent| -> ThreadHandler {
        let detail = detail.clone();
        let owner = owner.clone();
        std::rc::Rc::new(move |id, _, cx| {
            let (id, owner) = (id.clone(), owner.clone());
            detail.update(cx, |_, cx| {
                cx.emit(DetailAsk {
                    review: owner,
                    event: make(id),
                })
            });
        })
    };
    let fold: ThreadHandler = {
        let detail = detail.clone();
        let fold_owner = owner.clone();
        std::rc::Rc::new(move |id, _, cx| {
            let (id, owner) = (id.clone(), fold_owner.clone());
            detail.update(cx, |this, cx| {
                // Folding is the region's own reading state, but it is kept by
                // thread id, which two reviews share: a card drawn for another
                // review must not fold this review's thread of the same id.
                if this.drawn_for(owner.as_ref()) {
                    this.toggle_fold(&id, cx);
                }
            });
        })
    };
    let settle: discussion::SettleHandler = {
        let detail = detail.clone();
        let settle_owner = owner.clone();
        std::rc::Rc::new(move |id, how, _, cx| {
            let (id, owner) = (id.clone(), settle_owner.clone());
            detail.update(cx, |_, cx| {
                cx.emit(DetailAsk {
                    review: owner,
                    event: DetailEvent::SettleReply(id, how),
                })
            });
        })
    };
    Handlers {
        reply: by_thread(DetailEvent::ReplyTo),
        select: by_thread(DetailEvent::SelectThread),
        settle,
        fold,
        review: by_thread(|_| DetailEvent::ReplyReview),
        post: by_thread(|_| DetailEvent::ReplyPost),
        back: by_thread(|_| DetailEvent::ReplyBack),
        close: by_thread(|_| DetailEvent::ReplyClose),
        connect: by_thread(DetailEvent::ReplyConnect),
    }
}

/// The focus handle of a thread's card in the diff, made on first use. When the
/// keyboard moves into the card, the diff scrolls to the card's line, so a
/// control on the card is never left below the fold.
pub(super) fn card_focus(
    detail: &Entity<ReviewDetail>,
    id: &ThreadId,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::FocusHandle {
    detail.update(cx, |this, cx| {
        if let Some((handle, _)) = this.card_focus.get(id.as_str()) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        let thread = id.clone();
        let subscription = cx.on_focus_in(&handle, window, move |this, _, cx| {
            this.bring_thread_into_view(&thread, cx);
        });
        this.card_focus
            .insert(id.as_str().to_owned(), (handle.clone(), subscription));
        handle
    })
}

/// What the thread cards drawn in the diff need, held by the diff's annotation
/// renderer.
pub(super) struct InDiff {
    pub(super) detail: Entity<ReviewDetail>,
    pub(super) handlers: Handlers,
    pub(super) reply: Option<ReplyView>,
    pub(super) unfolded: std::collections::HashSet<String>,
    pub(super) sentinels: scroll::Sentinels,
}

impl InDiff {
    /// Draw one thread's card for the diff.
    pub(super) fn render(
        &self,
        shown: &ShownThread,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui_kit::AnyElement {
        let focus = card_focus(&self.detail, shown.thread.id(), window, cx);
        let replying = self
            .reply
            .as_ref()
            .filter(|reply| &reply.thread == shown.thread.id());
        div()
            .id(ElementId::Name(
                format!("proofread-thread-focus/{}", shown.thread.id().as_str()).into(),
            ))
            .track_focus(&focus)
            .child(thread_card::render(
                Card {
                    scope: "thread",
                    shown,
                    frame: thread_card::Frame::InDiff,
                    now: Clock::now(cx),
                    unfolded: self.unfolded.contains(shown.thread.id().as_str()),
                    reply: replying,
                    sentinel: replying.map(|_| self.sentinels.reply_sentinel()),
                },
                &self.handlers,
                cx,
            ))
            .into_any_element()
    }
}

impl ReviewDetail {
    /// Show the reply that is open under a thread, or none.
    pub fn set_reply(&mut self, reply: Option<ReplyView>, cx: &mut Context<Self>) {
        let same = self
            .reply
            .as_ref()
            .zip(reply.as_ref())
            .is_some_and(|(held, new)| held.input.entity_id() == new.input.entity_id());
        // A reply that opened, or changed what it shows (the wait, what will be
        // posted, a problem), is brought on screen; typing in it is not.
        self.reply_reveal |= match (&self.reply, &reply) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(held), Some(new)) => !same || held.look() != new.look(),
        };
        self.reply = reply;
        if !same {
            self.reply_drawn = Drawn::default();
        }
        cx.notify();
    }

    /// Say what the last thread command said, in the bar above the diff.
    pub fn set_thread_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        if self.thread_note != note {
            self.thread_note = note;
            cx.notify();
        }
    }

    /// Whether the thread is open in full, when it is long.
    pub fn is_unfolded(&self, id: &ThreadId) -> bool {
        self.unfolded.contains(id.as_str())
    }

    /// Fold a long thread to its first and last comments, or open it in full.
    pub(crate) fn toggle_fold(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        if !self.unfolded.remove(id.as_str()) {
            self.unfolded.insert(id.as_str().to_owned());
        }
        cx.notify();
    }

    /// The threads drawn in the diff: on a line, or on a file whose cards are
    /// not folded away with it and not drawn in a notice.
    pub(super) fn threads_in_the_diff(&self) -> Vec<ShownThread> {
        self.threads
            .iter()
            .flatten()
            .filter(|shown| match &shown.placement {
                Placement::Line { path, .. } => !self.scroll.is_collapsed(path),
                Placement::File { path } => {
                    !self.scroll.is_collapsed(path) && !self.cards_are_in_the_notice(path)
                }
                Placement::Outdated => false,
            })
            .cloned()
            .collect()
    }

    /// The annotations those threads make in the diff.
    pub(super) fn thread_annotations(&self, shown: &[ShownThread]) -> Vec<DiffAnnotation> {
        shown
            .iter()
            .filter_map(|shown| match &shown.placement {
                Placement::Line { path, side, line } => Some(DiffAnnotation::line(
                    card_id(shown.thread.id()),
                    DiffLinePosition::new(path.clone(), diff_side(*side), *line),
                )),
                Placement::File { path } => Some(DiffAnnotation::file(
                    card_id(shown.thread.id()),
                    path.clone(),
                )),
                Placement::Outdated => None,
            })
            .collect()
    }

    /// The threads on the file at `path` as a whole, which stand in a notice's
    /// place when the diff is covered by it.
    pub(super) fn notice_threads(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let path = self.selected_file_path()?;
        if !self.cards_are_in_the_notice(&path) {
            return None;
        }
        let here: Vec<&ShownThread> = self
            .threads
            .iter()
            .flatten()
            .filter(|shown| matches!(&shown.placement, Placement::File { path: found } if found == &path))
            .collect();
        if here.is_empty() {
            return None;
        }
        let handlers = handlers(&cx.entity(), self.owner.clone());
        let now = Clock::now(cx);
        Some(
            div()
                .id("proofread-file-threads")
                .role(Role::Group)
                .test_support()
                .aria_label(format!(
                    "Threads on {} about this file",
                    self.thread_provider
                ))
                .flex()
                .flex_col()
                .gap_2()
                .children(here.into_iter().map(|shown| {
                    let replying = self
                        .reply
                        .as_ref()
                        .filter(|reply| &reply.thread == shown.thread.id());
                    thread_card::render(
                        Card {
                            scope: "thread",
                            shown,
                            frame: thread_card::Frame::Column,
                            now,
                            unfolded: self.is_unfolded(shown.thread.id()),
                            reply: replying,
                            sentinel: replying.map(|_| self.scroll.sentinels().reply_sentinel()),
                        },
                        &handlers,
                        cx,
                    )
                }))
                .into_any_element(),
        )
    }

    /// Scroll the diff so the card of thread `id` is where it can be read.
    pub(super) fn bring_thread_into_view(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        let Some(placement) = self
            .threads
            .iter()
            .flatten()
            .find(|shown| shown.thread.id() == id)
            .map(|shown| shown.placement.clone())
        else {
            return;
        };
        match placement {
            Placement::Line { path, side, line } => {
                let position = DiffLinePosition::new(path, diff_side(side), line);
                self.scroll.bring_line_to_top(position, cx);
            }
            Placement::File { path } => self.scroll.bring_file_to_top(&path, cx),
            Placement::Outdated => {}
        }
    }

    /// The diff draws only the rows on screen, and draws a card one frame after
    /// the reply changed what it shows, so a reply whose card scrolled away, or
    /// whose field was replaced by what will be posted (or back), is not drawn
    /// for a frame and the window lets go of the keyboard it held. When it is
    /// drawn again, the keyboard goes back into the part that is there, if that
    /// is where the reviewer had left it.
    pub(super) fn keep_reply_focus(
        &mut self,
        drawn_now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Drawn {
            drawn: drawn_before,
            held,
        } = self.reply_drawn;
        let Some(view) = self.reply.as_ref().filter(|_| drawn_now) else {
            // Not drawn: what was true when it last was still is.
            self.reply_drawn = Drawn { drawn: false, held };
            return;
        };
        let stage = view.look().0;
        let changed = self.reply_stage != Some(stage);
        self.reply_stage = Some(stage);
        let field = view.input.read(cx).focus_handle(cx);
        let wanted = match view.stage {
            thread_card::ReplyStage::Confirm(_) => view.focus.clone(),
            _ => field.clone(),
        };
        if held && (!drawn_before || changed) {
            wanted.focus(window, cx);
        }
        self.reply_drawn = Drawn {
            drawn: true,
            held: wanted.is_focused(window)
                || field.is_focused(window)
                || view.focus.is_focused(window),
        };
    }

    /// Bring an opened or changed reply on screen once it is drawn, if it is not
    /// wholly there.
    pub(super) fn reveal_reply(&mut self, visible: Option<bool>, cx: &mut Context<Self>) {
        let Some(visible) = visible.filter(|_| self.reply_reveal) else {
            return;
        };
        self.reply_reveal = false;
        if !visible && let Some(thread) = self.reply.as_ref().map(|reply| reply.thread.clone()) {
            self.bring_thread_into_view(&thread, cx);
        }
    }

    /// The keyboard was just put in the reply, which may not be drawn yet.
    pub fn expect_keyboard_in_reply(&mut self) {
        self.reply_drawn.held = true;
    }

    /// Show a thread where it can be read and written in: its file opened, and
    /// its line at the top. A thread that has no place in this comparison has no
    /// card in the diff and is not revealed.
    pub fn make_room_for_thread(&mut self, placement: &Placement, cx: &mut Context<Self>) -> bool {
        let path = match placement {
            Placement::Line { path, .. } | Placement::File { path } => path,
            Placement::Outdated => return false,
        };
        self.scroll.collapse(path, false, cx);
        self.reveal_thread(placement, cx)
    }
}
