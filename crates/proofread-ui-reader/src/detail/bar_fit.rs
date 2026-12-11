//! Choose the diff bar's View menu from the layout of its controls. The
//! flexible path slot gets the space left over by the fixed controls, so its
//! width tells us when the switches can come back without wrapping again.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{Bounds, Div, Pixels, Window, base::ElementExt as _};

#[derive(Clone, Copy)]
struct InlineWidth {
    width: Pixels,
    rem: Pixels,
    files_switch: bool,
}

#[derive(Default)]
pub(super) struct BarFit {
    /// Set only while the switches are in the menu.
    folded: Rc<Cell<Option<InlineWidth>>>,
}

impl BarFit {
    pub(super) fn frame(&self, rem: Pixels, files_switch: bool) -> BarFrame {
        BarFrame {
            folded: self.folded.clone(),
            previous: self
                .folded
                .get()
                .filter(|w| w.files_switch == files_switch && w.rem == rem),
            rem,
            files_switch,
            spare: Default::default(),
            controls: Default::default(),
        }
    }
}

pub(super) struct BarFrame {
    folded: Rc<Cell<Option<InlineWidth>>>,
    previous: Option<InlineWidth>,
    rem: Pixels,
    files_switch: bool,
    spare: Rc<Cell<Pixels>>,
    controls: Rc<Cell<Pixels>>,
}

impl BarFrame {
    pub(super) fn compact(&self) -> bool {
        self.previous.is_some()
    }

    pub(super) fn path_slot(&self, slot: Div) -> Div {
        let spare = self.spare.clone();
        slot.on_prepaint(move |bounds, _, _| spare.set(bounds.size.width))
    }

    pub(super) fn switches(&self, controls: Div) -> Div {
        let width = self.controls.clone();
        controls.on_prepaint(move |bounds, _, _| width.set(bounds.size.width))
    }

    pub(super) fn observe(self, row: Div) -> Div {
        row.on_children_prepainted(move |children, window, _| self.laid_out(&children, window))
    }

    fn laid_out(&self, children: &[Bounds<Pixels>], window: &mut Window) {
        let (Some(first), Some(last)) = (children.first(), children.last()) else {
            return;
        };
        let wrapped = first.bottom() <= last.top();
        let width = self.controls.get();
        if wrapped && !self.compact() {
            self.folded.set(Some(InlineWidth {
                width,
                rem: self.rem,
                files_switch: self.files_switch,
            }));
            // A refresh during prepaint is ignored; present the new layout
            // on the next frame even when no further input arrives.
            window.request_animation_frame();
        } else if let Some(full) = self.previous {
            // Leave a pixel for layout rounding at the boundary; never alternate
            // between the two layouts on successive frames of the same size.
            let slack = gpui_kit::px(1.); // house-lint: allow raw-px a pixel of slack for fractional layout
            if !wrapped && self.spare.get() + width >= full.width + slack {
                self.folded.set(None);
                window.request_animation_frame();
            }
        } else {
            self.folded.set(None);
        }
    }
}
