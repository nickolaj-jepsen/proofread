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

/// The guards of every window that has one, so an application command can ask
/// each window to close the way its own close button would.
#[derive(Default)]
struct Guards(Vec<CloseGuard>);

impl gpui_kit::Global for Guards {}

/// Ask every window to close through its guard, as its close button does: a
/// window a participant must hold back stays, and goes once that participant is
/// done.
pub(crate) fn request_close_of_every_window(cx: &mut App) {
    let guards = std::mem::take(&mut cx.default_global::<Guards>().0);
    let open: Vec<CloseGuard> = guards
        .into_iter()
        .filter(|guard| cx.windows().contains(&guard.window))
        .collect();
    cx.default_global::<Guards>().0 = open.clone();
    // After the key's own dispatch ends: the window is being updated now, and a
    // participant answering for it must be able to read it.
    for guard in open {
        cx.defer(move |cx| guard.request_close(cx));
    }
}

/// The installed guard, held by whoever may finish a participant's work.
#[derive(Clone)]
pub(crate) struct CloseGuard {
    delays: Rc<RefCell<Vec<CloseDelay>>>,
    deferred: Rc<Cell<bool>>,
    window: AnyWindowHandle,
}

impl CloseGuard {
    /// Ask for the window to close, as its close button would: every participant
    /// is asked, a refusal is remembered and completed later, and a close
    /// nobody refuses removes the window.
    pub(crate) fn request_close(&self, cx: &mut App) {
        let mut wait = false;
        {
            let mut delays = self.delays.borrow_mut();
            for delay in delays.iter_mut() {
                wait |= delay(cx);
            }
        }
        self.deferred.set(wait);
        if !wait {
            let _ = self
                .window
                .update(cx, |_, window, _| window.remove_window());
        }
    }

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
        // The close is forgotten only once the window is actually going; a
        // removal that could not run now (the window is mid-update, say) leaves
        // the request waiting, so the next completion or close request retries it
        // instead of leaving the reviewer with a window nobody closes.
        if self
            .window
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
        {
            self.deferred.set(false);
        }
    }
}

/// Install the window's one normal-close guard over every participant.
///
/// Participants are asked in order and all of them run: one that is still
/// working must not hide the fact that another also is. A participant that
/// finishes while the close is deferred completes it through the returned
/// [`CloseGuard`].
pub(crate) fn install(window: &mut Window, delays: Vec<CloseDelay>, cx: &mut App) -> CloseGuard {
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
    cx.default_global::<Guards>().0.push(guard.clone());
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
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, VisualContext as _};
    use std::cell::Cell;
    use std::rc::Rc;

    /// Supplemental: the guard asks every participant, remembers a refusal, and
    /// lets go once the last refusal is gone.
    ///
    /// The production UI scenarios in `tests/integration/restore.rs` drive the real platform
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
        visual.cx.update(|cx| guard.complete(cx));
        assert!(!guard.deferred(), "the completed close is forgotten");
        assert_eq!(asks.get(), 4, "both participants were asked again");
        // Whether the window the guard removed is gone is asserted through the
        // production composition in `tests/integration/restore.rs`, where the real window
        // and the real writer exist; here the composition rule is the subject.
    }

    /// Supplemental: whichever of the two participants finishes last completes
    /// the close, in either order, and neither order removes the window early.
    ///
    /// The participants stand for the two real ones — a native checkout write and
    /// the workspace state save — which the production scenarios in
    /// `tests/integration/restore.rs` drive together with a real repository and a real store.
    /// That seam cannot force one completion order deterministically without an
    /// artificial delay, so the ordering rule itself is pinned here on the real
    /// production guard: a completion re-asks every participant and removes the
    /// window only when all have let go.
    #[gpui_kit::test]
    fn the_last_finishing_participant_completes_the_close_in_either_order(cx: &mut TestAppContext) {
        for native_first in [false, true] {
            let native_busy = Rc::new(Cell::new(true));
            let state_busy = Rc::new(Cell::new(true));
            let native = {
                let busy = Rc::clone(&native_busy);
                Box::new(move |_: &mut App| busy.get())
            };
            let state = {
                let busy = Rc::clone(&state_busy);
                Box::new(move |_: &mut App| busy.get())
            };
            let visual = cx.add_empty_window();
            let window = visual.window_handle();
            let guard = visual.update(|window, cx| install(window, vec![native, state], cx));

            assert!(
                !visual.simulate_close(),
                "both participants are busy, so the close waits"
            );
            // The participant that finishes first completes nothing by itself.
            if native_first {
                native_busy.set(false);
            } else {
                state_busy.set(false);
            }
            visual.cx.update(|cx| guard.complete(cx));
            assert!(
                guard.deferred(),
                "one participant is still busy, so the close is still deferred \
                 (native first: {native_first})"
            );
            assert!(
                !window_is_gone(visual, window),
                "the window is still there while a participant works \
                 (native first: {native_first})"
            );

            // The last one to finish completes the close the reviewer asked for.
            if native_first {
                state_busy.set(false);
            } else {
                native_busy.set(false);
            }
            visual.cx.update(|cx| guard.complete(cx));
            assert!(
                !guard.deferred(),
                "the close is completed once both participants are done \
                 (native first: {native_first})"
            );
            assert!(
                window_is_gone(visual, window),
                "the deferred close removed the window without a second request \
                 (native first: {native_first})"
            );
        }
    }

    /// Whether the platform has finished removing this window.
    fn window_is_gone(cx: &mut gpui_kit::VisualTestContext, window: AnyWindowHandle) -> bool {
        for _ in 0..200 {
            cx.run_until_parked();
            if cx.windows().is_empty() {
                return true;
            }
            let _ = cx.update_window(window, |_, window, cx| window.render_frame(cx));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        cx.windows().is_empty()
    }
}
