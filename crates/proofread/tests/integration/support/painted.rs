//! A frame of the window as painted: the outlines and fills a reviewer's eye
//! can find.
//!
//! GPUI paints a plain border as four solid strips that share the box's
//! bounds and are each masked to their own side, so an outline is found as
//! four such strips of one color around exactly the box asked about.
use gpui_kit::{Bounds, Hsla, Pixels, Window};

/// An outline drawn on all four sides of one box.
pub struct Outline {
    /// The thinnest of its four sides, in window pixels.
    pub thickness: f32,
    pub color: Hsla,
    /// The solid surface the outline is drawn over.
    pub backdrop: Hsla,
}

fn luminance(color: Hsla) -> f32 {
    let rgb = gpui_kit::Rgba::from(color);
    let channel = |value: f32| {
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(rgb.r) + 0.7152 * channel(rgb.g) + 0.0722 * channel(rgb.b)
}

/// `top` laid over the opaque `bottom`.
fn over(top: Hsla, bottom: Hsla) -> Hsla {
    let (t, b) = (gpui_kit::Rgba::from(top), gpui_kit::Rgba::from(bottom));
    gpui_kit::Rgba {
        r: t.r * t.a + b.r * (1. - t.a),
        g: t.g * t.a + b.g * (1. - t.a),
        b: t.b * t.a + b.b * (1. - t.a),
        a: 1.,
    }
    .into()
}

/// The WCAG contrast ratio of two opaque colors.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    let (light, dark) = if a > b { (a, b) } else { (b, a) };
    (light + 0.05) / (dark + 0.05)
}

/// `[left, top, right, bottom]` in window pixels.
fn edges(bounds: Bounds<Pixels>) -> [f32; 4] {
    [
        f32::from(bounds.left()),
        f32::from(bounds.top()),
        f32::from(bounds.right()),
        f32::from(bounds.bottom()),
    ]
}

/// The nearest solid surface painted before quad `first` that covers `want`.
fn backdrop_before(quads: &[gpui_kit::Quad], first: usize, want: [f32; 4], scale: f32) -> Hsla {
    quads[..first]
        .iter()
        .rev()
        .filter(|below| {
            let bounds = [
                below.bounds.left().0 / scale,
                below.bounds.top().0 / scale,
                below.bounds.right().0 / scale,
                below.bounds.bottom().0 / scale,
            ];
            bounds[0] <= want[0] + 1.5
                && bounds[1] <= want[1] + 1.5
                && bounds[2] >= want[2] - 1.5
                && bounds[3] >= want[3] - 1.5
        })
        .filter_map(|below| below.background.as_solid())
        .find(|solid| solid.a > 0.99)
        .unwrap_or(gpui_kit::white())
}

/// The outlines of the last painted frame that surround exactly `target`.
pub fn outlines_around(window: &Window, target: Bounds<Pixels>, slack: f32) -> Vec<Outline> {
    let scale = window.scale_factor();
    let want = edges(target);
    let near = |a: f32, b: f32| (a - b).abs() <= slack;
    let quads = window.painted_quads();
    // Each solid strip over the box: (side, thickness, color, index).
    let mut strips: Vec<(usize, f32, Hsla, usize)> = Vec::new();
    for (index, quad) in quads.iter().enumerate() {
        let Some(color) = quad.background.as_solid().filter(|color| color.a >= 0.4) else {
            continue;
        };
        let outer = [
            quad.bounds.left().0 / scale,
            quad.bounds.top().0 / scale,
            quad.bounds.right().0 / scale,
            quad.bounds.bottom().0 / scale,
        ];
        if !(0..4).all(|side| near(outer[side], want[side])) {
            continue;
        }
        let mask = [
            quad.content_mask.bounds.left().0 / scale,
            quad.content_mask.bounds.top().0 / scale,
            quad.content_mask.bounds.right().0 / scale,
            quad.content_mask.bounds.bottom().0 / scale,
        ];
        let (width, height) = (want[2] - want[0], want[3] - want[1]);
        // A strip hugs one side and spans most of it (the left and right
        // strips stop short of the corners the top and bottom ones cover).
        let (mask_width, mask_height) = (mask[2] - mask[0], mask[3] - mask[1]);
        let sides = [
            (
                0,
                near(mask[0], want[0]) && mask_height >= height / 2.,
                mask_width,
                width,
            ),
            (
                1,
                near(mask[1], want[1]) && mask_width >= width / 2.,
                mask_height,
                height,
            ),
            (
                2,
                near(mask[2], want[2]) && mask_height >= height / 2.,
                mask_width,
                width,
            ),
            (
                3,
                near(mask[3], want[3]) && mask_width >= width / 2.,
                mask_height,
                height,
            ),
        ];
        for (side, hugs, thickness, span) in sides {
            if hugs && thickness < span / 2. {
                strips.push((side, thickness, color, index));
            }
        }
    }
    let mut outlines = Vec::new();
    // A rounded border is one quad that keeps its widths.
    for (index, quad) in quads.iter().enumerate() {
        let widths = quad.border_widths;
        let thickness = [widths.top.0, widths.right.0, widths.bottom.0, widths.left.0]
            .into_iter()
            .fold(f32::MAX, f32::min)
            / scale;
        let outer = [
            quad.bounds.left().0 / scale,
            quad.bounds.top().0 / scale,
            quad.bounds.right().0 / scale,
            quad.bounds.bottom().0 / scale,
        ];
        if thickness > 0.
            && quad.border_color.a >= 0.4
            && (0..4).all(|side| near(outer[side], want[side]))
        {
            // What the outline is drawn over: for a ring outside the
            // element that is the surface around it, not the element's fill.
            let backdrop = backdrop_before(&quads, index, outer, scale);
            outlines.push(Outline {
                thickness,
                color: over(quad.border_color, backdrop),
                backdrop,
            });
        }
    }
    for &(_, _, color, _) in &strips {
        let same: Vec<_> = strips.iter().filter(|strip| strip.2 == color).collect();
        if !(0..4).all(|side| same.iter().any(|strip| strip.0 == side)) {
            continue;
        }
        let thickness = (0..4)
            .map(|side| {
                same.iter()
                    .filter(|strip| strip.0 == side)
                    .map(|strip| strip.1)
                    .fold(0., f32::max)
            })
            .fold(f32::MAX, f32::min);
        let first = same.iter().map(|strip| strip.3).min().unwrap_or_default();
        let backdrop = backdrop_before(&quads, first, want, scale);
        outlines.push(Outline {
            thickness,
            color: over(color, backdrop),
            backdrop,
        });
        break;
    }
    outlines
}
