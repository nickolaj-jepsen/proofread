use gpui_kit::component::dialog::{DialogEntrance, DialogId};
use proofread_keys::key_text;
use proofread_theme::at_base;

use super::settings_pages::SettingsPages;
use super::*;
use crate::OpenSettings;

pub(super) const WIDTH: Rems = at_base(880.);

const HEIGHT: Rems = at_base(580.);

/// What the dialog spends above its pages and around itself, which they must
/// leave: the dialog would otherwise scroll the pages and their list as one.
const AROUND_PAGES: Rems = at_base(84.);

const PADDING: Rems = at_base(14.);

type Held = Box<dyn FnOnce(&mut Proofread, &mut Window, &mut Context<Proofread>)>;

pub(super) struct SettingsModal {
    dialog: DialogId,
    pages: Entity<SettingsPages>,
    /// What finished behind the settings and waits for them to close.
    held: Vec<Held>,
}

impl Proofread {
    /// At the setting `at`, when one is named. Open settings move to it.
    pub(super) fn open_settings(
        &mut self,
        at: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.show(at, window, cx));
            return;
        }
        if self.picker.take().is_some() {
            window.close_dialog(cx);
        }
        // Another dialog can hold text that is not kept anywhere, such as a
        // token, so it is not closed for this one.
        if window.has_active_dialog(cx) {
            return;
        }
        self.close_narrow_list(window, cx);
        let pages = cx.new(|cx| {
            SettingsPages::new(
                self.preferences.clone(),
                self.extensions.clone(),
                window,
                cx,
            )
        });
        let this = cx.entity();
        let shown = pages.clone();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let rem = window.rem_size();
            let room = window.viewport_size().height - AROUND_PAGES.to_pixels(rem);
            let height = HEIGHT.to_pixels(rem).min(room).max(Pixels::ZERO);
            let padding = PADDING.to_pixels(rem);
            let this = this.clone();
            let closed = shown.entity_id();
            dialog
                .title("Settings")
                .w(WIDTH.to_pixels(rem))
                .centered()
                // At once, as the palette, which can take its place.
                .entrance(DialogEntrance::None)
                .pt(padding)
                .px(padding)
                .pb_0()
                .child(
                    div()
                        .h(height)
                        .mx(-padding)
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(shown.clone()),
                )
                // Enter in a field enters what is typed there.
                .on_ok(|_, _, _| false)
                .on_close(move |_, window, cx| {
                    this.update(cx, |this, cx| this.settings_closed(closed, window, cx));
                })
        });
        self.settings = Some(SettingsModal {
            dialog,
            pages: pages.clone(),
            held: Vec::new(),
        });
        pages.update(cx, |pages, cx| pages.show(at, window, cx));
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.settings {
            let pages = open.pages.entity_id();
            window.close_dialog_by_id(open.dialog, cx);
            self.settings_closed(pages, window, cx);
        }
    }

    fn settings_closed(
        &mut self,
        pages: gpui_kit::EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self
            .settings
            .take_if(|open| open.pages.entity_id() == pages)
        else {
            return;
        };
        closed.pages.update(cx, |pages, cx| pages.keep_typed(cx));
        for held in closed.held {
            cx.defer_in(window, held);
        }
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
        match &mut self.settings {
            Some(open) => open.held.push(Box::new(run)),
            None => run(self, window, cx),
        }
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
