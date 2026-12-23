use gpui_kit::SharedString;
use gpui_kit::component::dialog::{DialogEntrance, DialogId};
use gpui_kit::component::window_paddings;
use proofread_keys::key_text;
use proofread_theme::at_base;

use super::settings_pages::SettingsPages;
use super::*;
use crate::OpenSettings;

const WIDTH: Rems = at_base(880.);

const HEIGHT: Rems = at_base(580.);

const PADDING: Rems = at_base(14.);

/// Where the Kit puts the close button at the least, half of the button, half
/// of the title's line, and the gap under the title.
const CLOSE_TOP: Pixels = gpui_kit::px(8.); // house-lint: allow raw-px the Kit's own distance
const HALF_CLOSE: Rems = Rems(0.75);
const HALF_TITLE: Rems = Rems(0.625);
const UNDER_TITLE: Rems = Rems(0.5);

/// What the Kit lets a dialog take: the window without the margins.
fn room(window: &Window, cx: &App) -> gpui_kit::Size<Pixels> {
    let edges = window_paddings(window);
    let margins = cx.theme().spacing_tokens().lg * 2.;
    let window = window.viewport_size();
    gpui_kit::size(
        (window.width - edges.left - edges.right - margins).max(Pixels::ZERO),
        (window.height - edges.top - edges.bottom - margins).max(Pixels::ZERO),
    )
}

/// A dialog of this size, less where the window is smaller, and what is under
/// its title, up to the dialog's edges. With the width it takes.
pub(super) fn framed(
    dialog: Dialog,
    size: gpui_kit::Size<Rems>,
    window: &Window,
    cx: &App,
) -> (Dialog, gpui_kit::Div, Pixels) {
    let rem = window.rem_size();
    let room = room(window, cx);
    // The title's middle level with the close button's.
    let top = CLOSE_TOP + HALF_CLOSE.to_pixels(rem) - HALF_TITLE.to_pixels(rem);
    let border = window.pixel_snap(gpui_kit::px(1.)) * 2.; // house-lint: allow raw-px the dialog's border
    let above = top + (HALF_TITLE.to_pixels(rem) * 2.) + UNDER_TITLE.to_pixels(rem);
    // No more than there is, or the dialog scrolls what is in it as one.
    let height = size.height.to_pixels(rem).min(room.height) - above - border;
    let width = size.width.to_pixels(rem);
    let padding = PADDING.to_pixels(rem);
    let dialog = dialog
        .w(width)
        .centered()
        // At once, as the palette, which can take its place.
        .entrance(DialogEntrance::None)
        .pt(top)
        .px(padding)
        .pb_0();
    let body = div()
        .h(height.max(Pixels::ZERO))
        .mx(-padding)
        .border_t_1()
        .border_color(cx.theme().border);
    (dialog, body, width.min(room.width))
}

pub(super) fn width(window: &Window, cx: &App) -> Pixels {
    WIDTH
        .to_pixels(window.rem_size())
        .min(room(window, cx).width)
}

pub(super) type Held = Box<dyn FnOnce(&mut Proofread, &mut Window, &mut Context<Proofread>)>;

pub(super) struct SettingsModal {
    dialog: DialogId,
    pub(super) pages: Entity<SettingsPages>,
}

impl Proofread {
    /// At the setting `at`, when one is named. Open settings move to it.
    pub(super) fn open_settings(
        &mut self,
        at: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.show(at, window, cx));
            return;
        }
        let aside = self.put_lookup_aside(window, cx);
        if self.picker.take().is_some() {
            window.close_dialog(cx);
        }
        // Another dialog can hold what is not kept anywhere, so it is not
        // closed for this one.
        if window.has_active_dialog(cx) {
            return;
        }
        self.close_narrow_list(window, cx);
        let this = cx.weak_entity();
        let pages = cx.new(|cx| {
            SettingsPages::new(
                this.clone(),
                self.preferences.clone(),
                self.extensions.clone(),
                self.telling.notices.clone(),
                window,
                cx,
            )
        });
        let this = cx.entity();
        let shown = pages.clone();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let this = this.clone();
            let closed = shown.entity_id();
            let (dialog, body, _) = framed(dialog, gpui_kit::size(WIDTH, HEIGHT), window, cx);
            dialog
                .title("Settings")
                .child(
                    body.key_context(crate::SETTINGS_KEY_CONTEXT)
                        .child(shown.clone()),
                )
                // Enter in a field enters what is typed there.
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    this.update(cx, |this, cx| this.settings_closed(closed, cx));
                })
        });
        self.settings = Some(SettingsModal {
            dialog,
            pages: pages.clone(),
        });
        pages.update(cx, |pages, cx| pages.show(at, window, cx));
        if let Some(aside) = aside {
            self.after_settings(window, cx, |this, window, cx| {
                this.take_lookup_back(aside, window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.settings {
            let pages = open.pages.entity_id();
            window.close_dialog_by_id(open.dialog, cx);
            self.settings_closed(pages, cx);
        }
    }

    fn settings_closed(&mut self, pages: gpui_kit::EntityId, cx: &mut Context<Self>) {
        let Some(closed) = self
            .settings
            .take_if(|open| open.pages.entity_id() == pages)
        else {
            return;
        };
        closed.pages.update(cx, |pages, cx| pages.keep_typed(cx));
        self.end_account_attempt(cx);
        self.preferences
            .update(cx, |preferences, cx| preferences.forget_save_problem(cx));
        self.extensions
            .update(cx, |host, _| host.forget_whole_removal());
        cx.notify();
    }

    /// Runs what would open a dialog or change the review, once the settings
    /// are no longer in front of it.
    pub(super) fn after_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.settings.is_some() || !self.held.is_empty() {
            self.held.push_back(Box::new(run));
            cx.notify();
        } else {
            run(self, window, cx);
        }
    }

    /// One at a time, and not over the palette that took the settings' place:
    /// each can open a dialog of its own.
    pub(super) fn run_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || window.has_active_dialog(cx) {
            return;
        }
        if let Some(held) = self.held.pop_front() {
            cx.defer_in(window, move |this, window, cx| {
                held(this, window, cx);
                cx.notify();
            });
        }
    }

    /// The window closes: what is typed counts as it does when they close.
    pub(super) fn keep_typed_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &self.settings {
            open.pages.update(cx, |pages, cx| pages.keep_typed(cx));
            self.end_account_attempt(cx);
        }
    }

    /// The zoom keys change a setting too, with no settings open to say that
    /// it could not be saved.
    pub(super) fn unsaved_setting(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.settings.is_some() {
            return None;
        }
        let problem = self.preferences.read(cx).save_problem()?.to_string();
        Some(
            Button::new("proofread-setting-not-saved")
                .ghost()
                .small()
                .min_w_0()
                .flex_shrink(1.)
                .label("Setting not saved")
                .text_color(cx.theme().danger)
                .accessibility_label(format!("Setting not saved. {problem}"))
                .tooltip(format!("{problem}. The change was undone."))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_settings(None, window, cx);
                }))
                .into_any_element(),
        )
    }

    /// An answer that arrives in the background moves the keyboard to what it
    /// is about, but not out of the settings.
    pub(super) fn take_answer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        take: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        let held = self
            .settings
            .is_some()
            .then(|| window.focused(cx))
            .flatten();
        take(self, window, cx);
        if self.settings.is_some()
            && let Some(held) = held
        {
            held.focus(window, cx);
        }
    }

    pub(super) fn render_settings_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = match key_text(&OpenSettings, cx) {
            Some(key) => format!("Settings ({key})"),
            None => "Settings".to_owned(),
        };
        Button::new("proofread-settings")
            .ghost()
            .flex_shrink_0()
            .icon(IconName::Settings)
            .accessibility_label(name)
            .tooltip_with_action("Settings", &OpenSettings, None)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_settings(None, window, cx);
            }))
            .into_any_element()
    }
}
