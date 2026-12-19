//! Plugins are asked while their view is drawn, and a desktop draws no window
//! that nobody can see. Then the function that a view gave when it was last
//! drawn is asked outside of a frame, for little and only while it is needed.
//! gpui-shell means it for drawing: look again when that is upgraded.

use std::cell::{Cell, RefCell};

use gpui_kit::{AnyWindowHandle, App, Global, Window};
use gpui_shell::ComponentDataCallback;

use crate::analyzer_surface::AnalyzerPayload;
use crate::bridge::ComparisonBridge;
use crate::forge::ForgeBridge;
use crate::forge_surface::ForgePayload;

/// The checks that go on while the window is not the active one. Nothing that
/// was confirmed to be sent does: it waits until the window is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnseenChecks {
    pub revisions: bool,
    pub waiting: bool,
}

#[derive(Clone)]
enum Surface {
    Forge(ForgePayload, ComponentDataCallback),
    Analyzer(AnalyzerPayload, ComponentDataCallback),
}

impl Surface {
    fn is_of_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Forge(one, _), Self::Forge(two, _)) => one.provider == two.provider,
            (Self::Analyzer(one, _), Self::Analyzer(two, _)) => one.analyzer == two.analyzer,
            _ => false,
        }
    }
}

#[derive(Default)]
struct Unseen {
    /// Each with the function of its last frame: an older one is refused.
    surfaces: RefCell<Vec<(AnyWindowHandle, Surface)>>,
    checks: Cell<UnseenChecks>,
    /// The number of the last request when the window was left.
    left_at: Cell<Option<u64>>,
    /// Several reasons to ask are one question.
    is_due: Cell<bool>,
    /// How often a plugin was asked, which only tests look at.
    asked: Cell<usize>,
}

impl Global for Unseen {}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(Unseen::default());
}

pub(crate) fn keep_forge(
    payload: &ForgePayload,
    compute: &ComponentDataCallback,
    window: &Window,
    cx: &App,
) {
    keep(Surface::Forge(payload.clone(), compute.clone()), window, cx);
}

pub(crate) fn keep_analyzer(
    payload: &AnalyzerPayload,
    compute: &ComponentDataCallback,
    window: &Window,
    cx: &App,
) {
    keep(
        Surface::Analyzer(payload.clone(), compute.clone()),
        window,
        cx,
    );
}

fn keep(surface: Surface, window: &Window, cx: &App) {
    if let Some(unseen) = cx.try_global::<Unseen>() {
        let mut surfaces = unseen.surfaces.borrow_mut();
        surfaces.retain(|(_, kept)| !kept.is_of_same(&surface));
        surfaces.push((window.window_handle(), surface));
    }
}

/// Lets go of the functions of plugins that are no longer loaded.
pub(crate) fn release(cx: &App) {
    let Some(unseen) = cx.try_global::<Unseen>() else {
        return;
    };
    let (forge, bridge) = (ForgeBridge::state(cx), ComparisonBridge::state(cx));
    unseen
        .surfaces
        .borrow_mut()
        .retain(|(_, surface)| match surface {
            Surface::Forge(of, _) => forge
                .as_ref()
                .is_some_and(|forge| forge.borrow().is_session(&of.provider, of.token)),
            Surface::Analyzer(of, _) => bridge
                .as_ref()
                .is_some_and(|bridge| bridge.borrow().analyzer_session(&of.analyzer) == of.token),
        });
}

pub(crate) fn set_checks(checks: UnseenChecks, cx: &App) {
    if let Some(unseen) = cx.try_global::<Unseen>() {
        unseen.checks.set(checks);
    }
}

pub(crate) fn set_active(is_active: bool, cx: &mut App) {
    let last = ForgeBridge::state(cx).map_or(0, |forge| forge.borrow().last_request());
    if let Some(unseen) = cx.try_global::<Unseen>() {
        unseen.left_at.set((!is_active).then_some(last));
    }
    ask(cx);
}

pub(crate) fn asked(cx: &App) -> usize {
    cx.try_global::<Unseen>()
        .map_or(0, |unseen| unseen.asked.get())
}

/// Asks what waits for an answer, soon and outside of any frame. A window that
/// is in use is left to draw.
pub(crate) fn ask(cx: &mut App) {
    let Some(unseen) = cx.try_global::<Unseen>() else {
        return;
    };
    if unseen.left_at.get().is_none() || unseen.is_due.replace(true) {
        return;
    }
    cx.defer(|cx| {
        let Some(unseen) = cx.try_global::<Unseen>() else {
            return;
        };
        unseen.is_due.set(false);
        let (checks, left_at) = (unseen.checks.get(), unseen.left_at.get());
        let Some(left_at) = left_at else {
            return;
        };
        let surfaces = unseen.surfaces.borrow().clone();
        for (window, surface) in surfaces {
            answer(window, &surface, checks, left_at, cx);
        }
    });
}

fn answer(
    window: AnyWindowHandle,
    surface: &Surface,
    checks: UnseenChecks,
    left_at: u64,
    cx: &mut App,
) {
    // A window that closed meanwhile has nobody to answer.
    let asked = match surface {
        Surface::Forge(payload, compute) => {
            let Some(forge) = ForgeBridge::state(cx) else {
                return;
            };
            let requests =
                forge
                    .borrow()
                    .unseen_requests(&payload.provider, payload.token, checks, left_at);
            if requests.is_empty() {
                return;
            }
            window.update(cx, |_, window, cx| {
                crate::forge_surface::answer_requests(
                    &forge, payload, compute, requests, window, cx,
                )
            })
        }
        Surface::Analyzer(payload, compute) => {
            let Some(bridge) = ComparisonBridge::state(cx) else {
                return;
            };
            let ask = bridge
                .borrow()
                .pending_analysis(&payload.analyzer, payload.token);
            let Some(ask) = ask else {
                return;
            };
            window.update(cx, |_, window, cx| {
                crate::analyzer_surface::answer_ask(&bridge, payload, compute, ask, window, cx);
            })
        }
    };
    if asked.is_ok()
        && let Some(unseen) = cx.try_global::<Unseen>()
    {
        unseen.asked.set(unseen.asked.get() + 1);
    }
}

/// Whether the function was of a frame before the last one, which says nothing
/// of the plugin: the next frame asks again.
pub(crate) fn is_outdated(error: &anyhow::Error) -> bool {
    error.to_string().contains("superseded render")
}
