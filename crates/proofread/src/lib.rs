//! Proofread's application composition boundary.
//!
//! [`application`] and [`launch`] are the production bootstrap used by the
//! desktop binary. Tests and future hosts compose the same window through
//! [`init`] and [`open`], so the exercised view is the one Proofread ships.

mod view;

pub use view::Proofread;

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Application, Bounds, Entity, QuitMode, Result,
    TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

/// The window title, also shown in the application's title band.
pub const APP_NAME: &str = "Proofread";

/// Initialize GPUI Kit's component facilities and theme.
///
/// Call this once, before opening a window.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
}

/// The production application: GPUI Kit's assets and explicit quit on close.
///
/// Quitting explicitly, rather than relying on the platform default, keeps the
/// process lifetime tied to [`launch`]'s last-window close handling.
pub fn application() -> Application {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
}

/// Open the production window and return its handle and the application view.
pub fn open(cx: &mut App) -> Result<(AnyWindowHandle, Entity<Proofread>)> {
    let options = window_options(cx);
    gpui_kit::open_window(options, cx, |_window, cx| cx.new(|_| Proofread::new()))
}

/// Launch Proofread: initialize the layers, open the window, and quit when the
/// last window closes.
pub fn launch(cx: &mut App) {
    init(cx);

    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    open(cx).expect("failed to open the Proofread window");
}

/// The production window: identity, initial size, minimum size, and title.
fn window_options(cx: &App) -> WindowOptions {
    let initial_size = size(px(1100.), px(720.));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            initial_size,
            cx,
        ))),
        window_min_size: Some(size(px(640.), px(480.))),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some("dev.proofread.Proofread".into()),
        ..Default::default()
    }
}
