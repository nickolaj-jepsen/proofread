use gpui_kit::base::{StyledExt as _, h_flex, v_flex};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window, div,
};
use std::rc::Rc;

use gpui_shell::ScriptView;

use crate::host::ExtensionHost;
use crate::{PLUGIN_SLOT_HEIGHT, PLUGIN_SLOT_MIN_HEIGHT};

/// What a button does to the plugin with this id.
pub type PluginCommand = Rc<dyn Fn(&str, &mut Window, &mut App)>;

pub struct PluginSlot {
    host: Entity<ExtensionHost>,
    turn_off: PluginCommand,
    open: PluginCommand,
    _host_subscription: Subscription,
}

impl PluginSlot {
    /// Stopping a plugin can close what is open, so that is the owner's to do.
    pub fn new(
        host: Entity<ExtensionHost>,
        turn_off: PluginCommand,
        open: PluginCommand,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe(&host, |_, _, cx| cx.notify());
        Self {
            host,
            turn_off,
            open,
            _host_subscription: subscription,
        }
    }
}

impl Render for PluginSlot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let bound = PLUGIN_SLOT_HEIGHT;

        let all: Vec<(String, String, Entity<ScriptView>, bool)> = self
            .host
            .read(cx)
            .loaded_views()
            .iter()
            .map(|loaded| {
                (
                    loaded.id.clone(),
                    loaded.name.clone(),
                    loaded.view.clone(),
                    loaded.headless,
                )
            })
            .collect();
        // A bundled plugin with nothing of its own to draw stays mounted, so it
        // can answer the host, but takes no room and shows no band.
        let hidden_views: Vec<Entity<ScriptView>> = all
            .iter()
            .filter(|(_, _, _, headless)| *headless)
            .map(|(_, _, view, _)| view.clone())
            .collect();
        let loaded: Vec<(String, String, Entity<ScriptView>)> = all
            .into_iter()
            .filter(|(_, _, _, headless)| !headless)
            .map(|(id, name, view, _)| (id, name, view))
            .collect();
        let failure = self.host.read(cx).failure().map(|failure| {
            let words = [failure.id(), failure.name(), failure.message()];
            words.map(str::to_owned)
        });
        if loaded.is_empty() && failure.is_none() && hidden_views.is_empty() {
            return div().into_any_element();
        }
        let mounted = (!hidden_views.is_empty()).then(|| {
            div()
                .id("proofread-plugin-headless")
                .size_0()
                .overflow_hidden()
                .children(hidden_views)
                .into_any_element()
        });
        let mut region = None;
        let mut alert = None;

        if !loaded.is_empty() {
            let names: Vec<&str> = loaded.iter().map(|(_, name, _)| name.as_str()).collect();
            let label = if names.len() == 1 {
                format!("Plugin view: {}", names[0])
            } else {
                format!("Plugin views: {}", names.join(", "))
            };
            // Stretched, not centred: a column taller than the band would otherwise
            // spill above it and put its header over what sits above the slot.
            let mut columns = h_flex().size_full().min_h_0().min_w_0().items_stretch();
            for (id, name, view) in loaded {
                let turn_off = self.turn_off.clone();
                let plugin = id.clone();
                let named = format!("Turn off {name}");
                columns = columns.child(
                    v_flex()
                        .id(format!("proofread-plugin-view/{id}"))
                        .role(Role::Group)
                        .test_support()
                        .aria_label(format!("Plugin view: {name}"))
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .id(format!("proofread-plugin-view-header/{id}"))
                                .role(Role::Heading)
                                .test_support()
                                .aria_label(format!("Plugin view: {name}"))
                                .flex_shrink_0()
                                .h_8()
                                .px_3()
                                .gap_2()
                                .border_b_1()
                                .border_color(theme.border)
                                .text_sm()
                                .font_medium()
                                .text_color(theme.muted_foreground)
                                .child("Plugin view")
                                .child(
                                    div()
                                        .id(format!("proofread-plugin-view-identity/{id}"))
                                        .test_support()
                                        .aria_label(id.clone())
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .child(name),
                                )
                                .child(
                                    Button::new(format!("proofread-plugin-turn-off/{id}"))
                                        .small()
                                        .ghost()
                                        .label("Turn off")
                                        .accessibility_label(named)
                                        .on_click(move |_: &ClickEvent, window, cx| {
                                            turn_off(&plugin, window, cx);
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .id(format!("proofread-plugin-view-body/{id}"))
                                .test_support()
                                .flex()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .overflow_hidden()
                                .child(div().size_full().overflow_y_scrollbar().child(view)),
                        ),
                );
            }
            region = Some(
                div()
                    .id("proofread-plugin-slot")
                    .role(Role::Region)
                    .test_support()
                    .aria_label(label)
                    .h(bound)
                    .min_h(PLUGIN_SLOT_MIN_HEIGHT)
                    .max_h(bound)
                    .flex_shrink_1()
                    .overflow_hidden()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(columns)
                    .into_any_element(),
            );
        }

        if let Some([plugin, name, message]) = failure {
            let host = self.host.clone();
            let open = self.open.clone();
            let heading = format!("Couldn't load {name}");
            alert = Some(
                v_flex()
                    .id("proofread-plugin-error")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(format!("{heading}: {message}"))
                    .max_h(bound)
                    .flex_shrink_1()
                    .overflow_hidden()
                    .gap_1()
                    .p_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        div()
                            .id("proofread-plugin-error-title")
                            .text_sm()
                            .font_medium()
                            .text_color(theme.danger)
                            .child(heading),
                    )
                    .child(
                        // The observed element is the outer one: a scroll owner
                        // wraps its element, so the id must not sit inside it.
                        div()
                            .id("proofread-plugin-error-message")
                            .test_support()
                            .aria_label(message.clone())
                            .min_h_0()
                            .child(
                                div()
                                    .max_h_24()
                                    .overflow_y_scrollbar()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(message),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("proofread-plugin-error-dismiss")
                                    .small()
                                    .outline()
                                    .label("Dismiss")
                                    .on_click(move |_: &ClickEvent, _window, cx| {
                                        host.update(cx, |host, cx| host.dismiss_failure(cx));
                                    }),
                            )
                            .child(
                                Button::new("proofread-plugin-error-open")
                                    .small()
                                    .ghost()
                                    .label("Open plugin…")
                                    .on_click(move |_: &ClickEvent, window, cx| {
                                        open(&plugin, window, cx);
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let mut parts: Vec<gpui_kit::AnyElement> =
            region.into_iter().chain(alert).chain(mounted).collect();
        match parts.len() {
            0 => div().into_any_element(),
            1 => parts.remove(0),
            _ => v_flex()
                .flex_shrink_1()
                .min_h_0()
                .children(parts)
                .into_any_element(),
        }
    }
}
