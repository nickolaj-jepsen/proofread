//! The old and the new picture of a file, compared by eye.

use std::sync::Arc;

use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants as _};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Render, RenderImage, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    img, relative,
};
use proofread_theme::at_base;
use proofread_viewer::{Frame, PicturePair, PictureSide};

/// A taller picture is drawn smaller, so that it fits in most windows.
const MOST_HEIGHT: f32 = 560.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureMode {
    SideBySide,
    Swipe,
    Overlay,
    Difference,
}

const MODES: [PictureMode; 4] = [
    PictureMode::SideBySide,
    PictureMode::Swipe,
    PictureMode::Overlay,
    PictureMode::Difference,
];

impl PictureMode {
    fn id(self) -> &'static str {
        match self {
            Self::SideBySide => "proofread-picture-side-by-side",
            Self::Swipe => "proofread-picture-swipe",
            Self::Overlay => "proofread-picture-overlay",
            Self::Difference => "proofread-picture-difference",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SideBySide => "Side by side",
            Self::Swipe => "Swipe",
            Self::Overlay => "Overlay",
            Self::Difference => "Difference",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::SideBySide => "Show the old picture beside the new one",
            Self::Swipe => "Show the old picture left of a line, the new one right of it",
            Self::Overlay => "Fade the new picture in over the old one",
            Self::Difference => "Mark the pixels that differ",
        }
    }

    /// What the slider says it does, in a mode that has one.
    fn slider(self) -> Option<&'static str> {
        match self {
            Self::Swipe => Some("How much of the old picture is shown"),
            Self::Overlay => Some("How much the new picture covers the old one"),
            Self::SideBySide | Self::Difference => None,
        }
    }
}

struct Drawn {
    frame: Arc<RenderImage>,
    width: f32,
    height: f32,
    facts: String,
}

enum Side {
    Missing,
    Problem(String),
    Shown(Drawn),
}

impl Side {
    fn of(side: &PictureSide) -> Self {
        match side {
            PictureSide::Missing => Self::Missing,
            PictureSide::Problem(problem) => Self::Problem(problem.clone()),
            PictureSide::Shown(picture) => Self::Shown(Drawn {
                frame: image(picture.frame()),
                width: picture.width(),
                height: picture.height(),
                facts: picture.facts(),
            }),
        }
    }

    fn drawn(&self) -> Option<&Drawn> {
        match self {
            Self::Shown(drawn) => Some(drawn),
            _ => None,
        }
    }
}

fn image(frame: Frame) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![frame]))
}

/// A pair made ready to be drawn. Making it copies every pixel, so it is done
/// away from the thread that draws.
pub struct PreparedPictures {
    original: Side,
    modified: Side,
    difference: Option<Arc<RenderImage>>,
    summary: String,
}

impl PreparedPictures {
    pub fn new(pair: &PicturePair) -> Self {
        let summary = match (pair.original(), pair.modified(), pair.difference()) {
            (_, _, Some(difference)) => difference.words(),
            (PictureSide::Missing, _, _) => "Added".to_owned(),
            (_, PictureSide::Missing, _) => "Removed".to_owned(),
            _ => "The two cannot be compared".to_owned(),
        };
        Self {
            original: Side::of(pair.original()),
            modified: Side::of(pair.modified()),
            difference: pair
                .difference()
                .map(|difference| image(difference.frame())),
            summary,
        }
    }

    /// The size both fit in, in the pixels of the files.
    fn canvas(&self) -> Option<(f32, f32)> {
        let sizes = [&self.original, &self.modified]
            .into_iter()
            .filter_map(Side::drawn)
            .map(|drawn| (drawn.width, drawn.height));
        sizes.reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    fn is_pair(&self) -> bool {
        self.original.drawn().is_some() && self.modified.drawn().is_some()
    }
}

pub struct PictureView {
    pictures: PreparedPictures,
    mode: PictureMode,
    slider: Entity<SliderState>,
    _slider: Subscription,
}

impl PictureView {
    pub fn new(pictures: PreparedPictures, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(50.)
        });
        // The window keeps what it has drawn until it is told to let go.
        cx.on_release(|this, cx| {
            let sides = [&this.pictures.original, &this.pictures.modified];
            let sides = sides.into_iter().filter_map(Side::drawn);
            let frames = sides.map(|drawn| Arc::clone(&drawn.frame));
            for frame in frames.chain(this.pictures.difference.clone()) {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        Self {
            pictures,
            mode: PictureMode::SideBySide,
            _slider: cx.observe(&slider, |_, _, cx| cx.notify()),
            slider,
        }
    }

    /// What there is to know before looking.
    pub fn summary(&self) -> &str {
        &self.pictures.summary
    }

    pub fn mode(&self) -> PictureMode {
        self.mode
    }

    fn choose(&mut self, mode: PictureMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    fn modes(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let theme = cx.theme();
        let mut group = ToggleGroup::new("proofread-picture-modes")
            .segmented()
            .single()
            .outline()
            .small()
            .on_click(move |checks, _, cx| {
                if let Some(mode) = crate::chosen::pressed(checks).and_then(|at| MODES.get(at)) {
                    view.update(cx, |view, cx| view.choose(*mode, cx));
                }
            });
        for mode in MODES {
            group = group.child(crate::chosen::option(
                Toggle::new(mode.id())
                    .label(mode.label())
                    .tooltip(mode.tooltip()),
                mode == self.mode,
                theme,
            ));
        }
        let slider = self.mode.slider().map(|label| {
            div().w(at_base(200.)).child(
                Slider::new(&self.slider)
                    .horizontal()
                    .accessibility_label(label),
            )
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                crate::chosen::keeps_keyboard(div().id("proofread-picture-mode"))
                    .role(Role::Group)
                    .test_support()
                    .aria_label("Compare the pictures")
                    .flex_shrink_0()
                    .child(group),
            )
            .children(slider)
            .into_any_element()
    }

    fn side(&self, side: &Side, name: &'static str, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (words, drawn) = match side {
            Side::Missing => return None,
            Side::Problem(problem) => (format!("{name}: {problem}"), None),
            Side::Shown(drawn) => (format!("{name} · {}", drawn.facts), Some(drawn)),
        };
        // Both by one scale, so that a change of size is seen.
        let shown = drawn
            .zip(self.pictures.canvas())
            .map(|(drawn, (_, height))| {
                let layer = layer(drawn, drawn.width, drawn.height);
                let canvas = canvas(drawn.width, drawn.height, cx).child(layer);
                fitted(canvas, drawn.width, scale(height))
            });
        Some(
            div()
                .id(name)
                .role(Role::Image)
                .test_support()
                .aria_label(words.clone())
                .flex()
                .flex_col()
                .flex_1()
                .min_w(at_base(120.))
                .gap_1()
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(words),
                )
                .children(shown)
                .into_any_element(),
        )
    }

    fn stacked(&self, before: &Drawn, after: &Drawn, cx: &App) -> AnyElement {
        let (width, height) = (
            before.width.max(after.width),
            before.height.max(after.height),
        );
        let at = self.slider.read(cx).value().end() / 100.;
        let canvas = canvas(width, height, cx);
        let canvas = match self.mode {
            PictureMode::Swipe => canvas
                .when(at > 0., |canvas| {
                    canvas.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(relative(at))
                            .overflow_hidden()
                            .child(layer(before, width * at, height)),
                    )
                })
                .when(at < 1., |canvas| {
                    let rest = 1. - at;
                    canvas.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .h_full()
                            .w(relative(rest))
                            .overflow_hidden()
                            .child(layer(after, width * rest, height).left(relative(-at / rest))),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(relative(at.min(0.998)))
                        .h_full()
                        .w_px()
                        .bg(cx.theme().primary),
                ),
            PictureMode::Overlay => canvas
                // Where the new one is transparent the old one would show.
                .when(at < 1., |canvas| canvas.child(layer(before, width, height)))
                .child(layer(after, width, height).opacity(at)),
            PictureMode::SideBySide | PictureMode::Difference => canvas.children(
                self.pictures
                    .difference
                    .clone()
                    .map(|difference| img(difference).absolute().top_0().left_0().size_full()),
            ),
        };
        let words = format!("{}: {}", self.mode.label(), self.pictures.summary);
        div()
            .id("proofread-picture-stacked")
            .role(Role::Image)
            .test_support()
            .aria_label(words)
            .child(fitted(canvas, width, scale(height)))
            .into_any_element()
    }
}

/// How much smaller than its file a picture of this height is drawn.
fn scale(height: f32) -> f32 {
    (MOST_HEIGHT / height).min(1.)
}

/// A box in the picture's proportions, for what is laid in it.
fn canvas(width: f32, height: f32, cx: &App) -> Div {
    div()
        .relative()
        .w_full()
        .aspect_ratio(width / height)
        // Without a colour of its own, as it is seen through the picture.
        .bg(proofread_theme::look(cx).column)
}

/// No larger than the picture and no wider than there is room for. Around the
/// canvas, not of it: its height follows from a width that is already limited.
fn fitted(canvas: Div, width: f32, scale: f32) -> Div {
    div().w_full().max_w(at_base(width * scale)).child(canvas)
}

/// A picture from the top left corner of a box that is `width` by `height` of
/// its pixels.
fn layer(drawn: &Drawn, width: f32, height: f32) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .w(relative(drawn.width / width))
        .h(relative(drawn.height / height))
        .child(img(Arc::clone(&drawn.frame)).size_full())
}

impl Render for PictureView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let modes = self.pictures.is_pair().then(|| self.modes(cx));
        let stacked = match (&self.pictures.original, &self.pictures.modified) {
            (Side::Shown(before), Side::Shown(after)) if self.mode != PictureMode::SideBySide => {
                Some(self.stacked(before, after, cx))
            }
            _ => None,
        };
        let pictures = stacked.unwrap_or_else(|| {
            div()
                .flex()
                .items_start()
                .gap_3()
                .children(self.side(&self.pictures.original, "Before", cx))
                .children(self.side(&self.pictures.modified, "After", cx))
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .children(modes)
            .child(pictures)
    }
}
