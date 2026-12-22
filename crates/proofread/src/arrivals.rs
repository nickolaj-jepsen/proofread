use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{AnyWindowHandle, App, Entity};

use crate::{Proofread, RepositoryLocation};

/// Tells the open window what a later `proofread` command named, from any thread.
#[derive(Clone)]
pub struct ArrivalSender(UnboundedSender<Option<RepositoryLocation>>);

impl ArrivalSender {
    /// `None` asks only for the window. False when no window takes it any more.
    pub fn send(&self, repository: Option<RepositoryLocation>) -> bool {
        self.0.unbounded_send(repository).is_ok()
    }
}

pub struct Arrivals(UnboundedReceiver<Option<RepositoryLocation>>);

pub fn arrivals() -> (ArrivalSender, Arrivals) {
    let (sender, receiver) = unbounded();
    (ArrivalSender(sender), Arrivals(receiver))
}

pub fn follow_arrivals(
    window: AnyWindowHandle,
    view: &Entity<Proofread>,
    mut arrivals: Arrivals,
    cx: &mut App,
) {
    let view = view.downgrade();
    cx.spawn(async move |cx| {
        while let Some(repository) = arrivals.0.next().await {
            let taken = window.update(cx, |_, window, cx| {
                window.activate_window();
                view.update(cx, |view, cx| {
                    if let Some(repository) = repository {
                        view.open_arrival(repository, window, cx);
                    }
                })
            });
            if !matches!(taken, Ok(Ok(()))) {
                return;
            }
        }
    })
    .detach();
}
