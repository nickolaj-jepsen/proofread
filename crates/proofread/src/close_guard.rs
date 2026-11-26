//! The window's single normal-close guard.
//!
//! A window has exactly one platform close callback
//! (`Window::on_window_should_close`), so every reason to defer a *normal* close
//! composes inside one closure instead of registering a second callback that
//! would silently replace the first.
//!
//! Each participant answers one question — "must this normal close wait?" — and
//! every participant is asked before the answer is given, so each can state its
//! own reason in the workspace rather than relying on being first. Two
//! participants exist: a repository checkout write, and this workspace's own
//! pending state save.
//!
//! A refused close is not dropped. The participant that finishes last asks the
//! guard again through [`CloseGuard::complete`], and the window goes then, so a
//! close the reviewer asked for does not have to be repeated. A participant that
//! refuses must therefore always be able to finish (or fail) its own work: a
//! write that could never complete would hold the window open for ever.
//!
//! What this cannot promise: a forced quit, `SIGTERM`, a crash, or power loss
//! bypass a normal close entirely. The window is kept alive only for as long as
//! the close the user initiated is being deferred.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::{AnyWindowHandle, App, Window};

/// One reason a normal close must wait, evaluated on every close request.
///
/// It returns `true` while it must defer the close, and may record why in its
/// own owner so the workspace can show a truthful reason.
pub(crate) type CloseDelay = Box<dyn FnMut(&mut App) -> bool>;

/// The installed guard, held by whoever may finish a participant's work.
#[derive(Clone)]
pub(crate) struct CloseGuard {
    delays: Rc<RefCell<Vec<CloseDelay>>>,
    deferred: Rc<Cell<bool>>,
    window: AnyWindowHandle,
}

impl CloseGuard {
    /// Whether a close the reviewer asked for is waiting for a participant.
    pub(crate) fn deferred(&self) -> bool {
        self.deferred.get()
    }

    /// Complete a close this guard deferred, once every participant is done.
    ///
    /// The guard is asked in full again — another participant may still be
    /// working — and only a close that now passes removes the window. Called by
    /// the participant that finished; the last one to finish closes the window,
    /// so the reviewer's request is honoured without a second click.
    pub(crate) fn complete(&self, cx: &mut App) {
        if !self.deferred.get() {
            return;
        }
        let mut wait = false;
        {
            let mut delays = self.delays.borrow_mut();
            for delay in delays.iter_mut() {
                wait |= delay(cx);
            }
        }
        if wait {
            return;
        }
        self.deferred.set(false);
        self.window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Install the window's one normal-close guard over every participant.
///
/// Participants are asked in order and all of them run: one that is still
/// working must not hide the fact that another also is. A participant that
/// finishes while the close is deferred completes it through the returned
/// [`CloseGuard`].
pub(crate) fn install(window: &mut Window, delays: Vec<CloseDelay>, cx: &App) -> CloseGuard {
    // The public close callback is an `Fn`, and it always runs on the UI
    // thread, so the participants are kept behind interior mutability rather
    // than requiring a second registration.
    let delays = Rc::new(RefCell::new(delays));
    let deferred = Rc::new(Cell::new(false));
    let window_handle = window.window_handle();
    let guard = CloseGuard {
        delays: Rc::clone(&delays),
        deferred: Rc::clone(&deferred),
        window: window_handle,
    };
    window.on_window_should_close(cx, move |_, cx| {
        let mut wait = false;
        let mut delays = delays.borrow_mut();
        for delay in delays.iter_mut() {
            wait |= delay(cx);
        }
        deferred.set(wait);
        !wait
    });
    guard
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Supplemental: the guard asks every participant, remembers a refusal, and
    /// lets go once the last refusal is gone.
    ///
    /// The production UI scenarios in `tests/restore.rs` drive the real platform
    /// callback and a real window; this test pins the composition rule the
    /// participants rely on: no participant is skipped because another one
    /// already refused, and a refusal is remembered until it is completed.
    #[gpui_kit::test]
    fn every_participant_is_asked_and_a_refusal_is_completed(cx: &mut TestAppContext) {
        let asks = Rc::new(Cell::new(0));
        let busy = Rc::new(Cell::new(true));
        let counted = {
            let asks = Rc::clone(&asks);
            Box::new(move |_: &mut App| {
                asks.set(asks.get() + 1);
                false
            })
        };
        let blocking = {
            let asks = Rc::clone(&asks);
            let busy = Rc::clone(&busy);
            Box::new(move |_: &mut App| {
                asks.set(asks.get() + 1);
                busy.get()
            })
        };

        let visual = cx.add_empty_window();
        let guard = visual.update(|window, cx| install(window, vec![counted, blocking], cx));
        assert!(
            !visual.simulate_close(),
            "the busy participant defers the close"
        );
        assert!(guard.deferred(), "the refused close is remembered");
        assert_eq!(asks.get(), 2, "both participants were asked");

        busy.set(false);
        visual.update(|_, cx| guard.complete(cx));
        assert!(!guard.deferred(), "the completed close is forgotten");
        assert_eq!(asks.get(), 4, "both participants were asked again");
        // Whether the window the guard removed is gone is asserted through the
        // production composition in `tests/restore.rs`, where the real window
        // and the real writer exist; here the composition rule is the subject.
    }
}
