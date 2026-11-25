//! Proofread's application composition boundary.
//!
//! [`application`] and [`launch`] are the production bootstrap used by the
//! desktop binary. Tests and future hosts compose the same window through
//! [`init`] and [`open`], so the exercised view is the one Proofread ships.

mod view;

pub use view::Proofread;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Application, Bounds, Entity, Pixels, QuitMode, Rems,
    Result, Size, TitlebarOptions, WindowBounds, WindowOptions, rems, size,
};

/// The window title, also shown in the application's title band.
pub const APP_NAME: &str = "Proofread";

/// The window's comfortable opening size, in rems.
pub const INITIAL_WINDOW_SIZE: Size<Rems> = size(rems(69.), rems(45.));

/// The smallest window the workspace is designed for, in rems.
///
/// The theme's base font is also the application's zoom scale, so the window
/// minimum follows it: a zoomed interface needs more room before both pane
/// minima fit, and a window that did not grow with it would clip them.
pub const MIN_WINDOW_SIZE: Size<Rems> = size(rems(40.), rems(30.));

/// Comfortable initial width of the subordinate history pane.
pub const HISTORY_INITIAL_WIDTH: Rems = rems(22.);

/// The narrowest history pane that still reads as a commit list.
pub const HISTORY_MIN_WIDTH: Rems = rems(15.);

/// The narrowest detail pane that still fits a side-by-side comparison.
pub const DETAIL_MIN_WIDTH: Rems = rems(22.);

/// Resolve [`MIN_WINDOW_SIZE`] against the application's current base font.
pub fn min_window_size(cx: &App) -> Size<Pixels> {
    let rem = cx.theme().font_size;
    size(
        MIN_WINDOW_SIZE.width.to_pixels(rem),
        MIN_WINDOW_SIZE.height.to_pixels(rem),
    )
}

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
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Proofread::new(window, cx))
    })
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
    let rem = cx.theme().font_size;
    let initial_size = size(
        INITIAL_WINDOW_SIZE.width.to_pixels(rem),
        INITIAL_WINDOW_SIZE.height.to_pixels(rem),
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            initial_size,
            cx,
        ))),
        window_min_size: Some(min_window_size(cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some("dev.proofread.Proofread".into()),
        ..Default::default()
    }
}
