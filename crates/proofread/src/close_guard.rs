//! The window's single normal-close guard.
//!
//! A window has exactly one platform close callback
//! (`Window::on_window_should_close`), so every reason to defer a *normal* close
//! composes inside one closure instead of registering a second callback that
//! would silently replace the first.
//!
//! Each participant answers one question — "must this normal close wait?" — and
//! every participant is asked before the answer is given, so each can state its
//! own reason in the workspace rather than relying on being first.
//!
//! Today there is one participant: the repository write in
//! [`crate::local_git::LocalGit`]. Application-state persistence adds a pending
//! flush beside it, through [`install`]'s participant list, and must not replace
//! the callback; a normal close waits while *any* participant is still working.
//!
//! What this cannot promise: a forced quit, `SIGTERM`, a crash, or power loss
//! bypass a normal close entirely, so no participant may describe its work as
//! atomic. The window is kept alive only for as long as the close the user
//! initiated is being deferred.

use std::cell::RefCell;

use gpui_kit::{App, Window};

/// One reason a normal close must wait, evaluated on every close request.
///
/// It returns `true` while it must defer the close, and may record why in its
/// own owner so the workspace can show a truthful reason.
pub(crate) type CloseDelay = Box<dyn FnMut(&mut App) -> bool>;

/// Install the window's one normal-close guard over every participant.
///
/// Participants are asked in order and all of them run: one that is still
/// working must not hide the fact that another also is.
pub(crate) fn install(window: &mut Window, delays: Vec<CloseDelay>, cx: &App) {
    // The public close callback is an `Fn`, and it always runs on the UI
    // thread, so the participants are kept behind interior mutability rather
    // than requiring a second registration.
    let delays = RefCell::new(delays);
    window.on_window_should_close(cx, move |_window, cx| {
        let mut defer = false;
        for delay in delays.borrow_mut().iter_mut() {
            defer |= delay(cx);
        }
        !defer
    });
}
