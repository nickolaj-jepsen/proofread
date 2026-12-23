use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::{AnyWindowHandle, App, Window};

/// A participant that refuses must always be able to finish (or fail) its own
/// work: a write that could never complete would hold the window open for ever.
pub(crate) type CloseDelay = Box<dyn FnMut(&mut App) -> bool>;

#[derive(Default)]
struct Guards(Vec<CloseGuard>);

impl gpui_kit::Global for Guards {}

#[derive(Default)]
struct QuitRequested(bool);

impl gpui_kit::Global for QuitRequested {}

pub(crate) fn request_quit(cx: &mut App) {
    cx.default_global::<QuitRequested>().0 = true;
    if cx.windows().is_empty() {
        cx.quit();
    } else {
        request_close_of_every_window(cx);
    }
}

pub(crate) fn is_quit_requested(cx: &App) -> bool {
    cx.try_global::<QuitRequested>()
        .is_some_and(|requested| requested.0)
}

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

// The command that closes one window is offered on macOS alone.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn request_close_of(window: AnyWindowHandle, cx: &mut App) {
    let guard = cx
        .default_global::<Guards>()
        .0
        .iter()
        .find(|guard| guard.window == window)
        .cloned();
    if let Some(guard) = guard {
        // Native menu dispatch can arrive during a window update.
        cx.defer(move |cx| guard.request_close(cx));
    } else {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
    }
}

#[derive(Clone)]
pub(crate) struct CloseGuard {
    delays: Rc<RefCell<Vec<CloseDelay>>>,
    deferred: Rc<Cell<bool>>,
    window: AnyWindowHandle,
}

impl CloseGuard {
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

    pub(crate) fn deferred(&self) -> bool {
        self.deferred.get()
    }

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
        // the request waiting, so the next completion or close request retries it.
        if self
            .window
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
        {
            self.deferred.set(false);
        }
    }
}

// A window has exactly one platform close callback: a second registration
// would silently replace the first.
pub(crate) fn install(window: &mut Window, delays: Vec<CloseDelay>, cx: &mut App) -> CloseGuard {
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
    }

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

    #[gpui_kit::test]
    fn closing_one_window_leaves_the_other_open(cx: &mut TestAppContext) {
        let first = cx.add_empty_window();
        let first_handle = first.window_handle();
        let asked = Rc::new(Cell::new(0));
        let asked_by_guard = Rc::clone(&asked);
        first.update(|window, cx| {
            install(
                window,
                vec![Box::new(move |_| {
                    asked_by_guard.set(asked_by_guard.get() + 1);
                    false
                })],
                cx,
            )
        });
        let second = cx.add_empty_window();
        let second_handle = second.window_handle();

        cx.update(|cx| request_close_of(first_handle, cx));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert!(!windows.contains(&first_handle));
        assert!(windows.contains(&second_handle));
        assert_eq!(asked.get(), 1, "the closing window's guard was asked");
    }

    #[gpui_kit::test]
    fn quit_without_a_window_is_still_a_quit_request(cx: &mut TestAppContext) {
        assert!(!cx.update(|cx| is_quit_requested(cx)));
        cx.update(request_quit);
        assert!(cx.update(|cx| is_quit_requested(cx)));
    }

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
