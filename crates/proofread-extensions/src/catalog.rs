//! The approval sheet: every discovered plugin, what it asks for, and the two
//! decisions the user can make before any of its code runs.

use gpui_kit::base::{StyledExt as _, h_flex, v_flex};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    div, prelude::FluentBuilder as _,
};

use crate::host::{ExtensionHost, PluginEntry, PluginStatus};

/// The plugin sheet's content: inert discovery plus approval and denial.
pub(crate) struct PluginCatalog {
    host: Entity<ExtensionHost>,
    _host_subscription: Subscription,
}

impl PluginCatalog {
    pub(crate) fn new(host: Entity<ExtensionHost>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&host, |_, _, cx| cx.notify());
        Self {
            host,
            _host_subscription: subscription,
        }
    }

    fn render_entry(&self, entry: &PluginEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let foreground = cx.theme().foreground;
        let muted_foreground = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let id = entry.id().to_owned();
        let status = self.host.read(cx).status(entry.id());
        let host_for_approve = self.host.clone();
        let approve_id = id.clone();
        let host_for_deny = self.host.clone();
        let deny_id = id.clone();
        let host_for_unload = self.host.clone();
        let unload_id = id.clone();

        v_flex()
            .id(format!("plugin-row-{}", entry.id()))
            .role(Role::Group)
            .test_support()
            .aria_label(format!(
                "{} {} — {}",
                entry.name(),
                entry.version(),
                status.label()
            ))
            .gap_2()
            .p_2()
            .border_b_1()
            .border_color(border)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .id(format!("plugin-name-{}", entry.id()))
                            .test_support()
                            .aria_label(entry.name())
                            .text_sm()
                            .font_medium()
                            .text_color(foreground)
                            .child(entry.name().to_owned()),
                    )
                    .child(
                        div()
                            .id(format!("plugin-identity-{}", entry.id()))
                            .test_support()
                            .aria_label(format!("{} {}", entry.id(), entry.version()))
                            .text_xs()
                            .text_color(muted_foreground)
                            .truncate()
                            .child(format!("{} · {}", entry.id(), entry.version())),
                    ),
            )
            .child({
                let requests = entry.request_summary();
                let lines: Vec<String> = entry.request_lines().to_vec();
                let known = entry.requests_are_known();
                div()
                    .id(format!("plugin-requests-{}", entry.id()))
                    .test_support()
                    .aria_label(requests)
                    .v_flex()
                    .gap_1()
                    .text_xs()
                    .child(
                        div()
                            .text_color(muted_foreground)
                            .child("Requests, from its own capabilities block:"),
                    )
                    .children(
                        lines
                            .into_iter()
                            .map(|line| div().text_color(foreground).child(line)),
                    )
                    .when(!known, |this| {
                        this.child(div().text_color(danger).child(
                            "The requested authority could not be read; approval is disabled.",
                        ))
                    })
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id(format!("plugin-status-{}", entry.id()))
                            .test_support()
                            .aria_label(status.label())
                            .text_xs()
                            .text_color(if status == PluginStatus::Denied {
                                muted_foreground
                            } else {
                                foreground
                            })
                            .child(status.label()),
                    )
                    .child(div().flex_1())
                    .when(status == PluginStatus::Loaded, |row| {
                        let host = host_for_unload.clone();
                        row.child(
                            Button::new(format!("plugin-unload-{}", unload_id))
                                .small()
                                .outline()
                                .label("Unload")
                                .on_click(move |_: &ClickEvent, _window, cx| {
                                    host.update(cx, |host, cx| host.unload_loaded(cx));
                                }),
                        )
                    })
                    .when(status != PluginStatus::Loaded, |row| {
                        row.child(
                            Button::new(format!("plugin-approve-{}", approve_id))
                                .small()
                                .outline()
                                .label("Approve and load")
                                .disabled(!entry.requests_are_known())
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    host_for_approve.update(cx, |host, cx| {
                                        host.approve(&approve_id, window, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new(format!("plugin-deny-{}", deny_id))
                                .small()
                                .ghost()
                                .label("Deny")
                                .on_click(move |_: &ClickEvent, _window, cx| {
                                    host_for_deny.update(cx, |host, cx| host.deny(&deny_id, cx));
                                }),
                        )
                    }),
            )
    }
}

impl Render for PluginCatalog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted_foreground = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let plugin_dir = self.host.read(cx).plugin_dir().display().to_string();
        let entries = self.host.read(cx).entries().to_vec();
        let problems = self
            .host
            .read(cx)
            .problems()
            .iter()
            .map(|problem| {
                (
                    problem.path().map(|path| path.display().to_string()),
                    problem.message().to_owned(),
                )
            })
            .collect::<Vec<_>>();
        let runtime_problem = self.host.read(cx).runtime_problem().map(str::to_owned);

        let mut content = v_flex()
            .gap_3()
            .child(
                div()
                    .id("plugins-intro")
                    .test_support()
                    .aria_label("Local plugins. Nothing runs until you approve it.")
                    .text_xs()
                    .text_color(muted_foreground)
                    .child("Local plugins. Nothing runs until you approve it."),
            )
            .child(
                div()
                    .id("plugins-directory")
                    .test_support()
                    .aria_label(plugin_dir.clone())
                    .text_xs()
                    .text_color(muted_foreground)
                    .truncate()
                    .child(plugin_dir),
            );

        if let Some(problem) = runtime_problem {
            content = content.child(
                div()
                    .id("plugins-runtime-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .text_xs()
                    .text_color(danger)
                    .child(problem),
            );
        }

        if entries.is_empty() && problems.is_empty() {
            content = content.child(
                div()
                    .id("plugins-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("No plugins found")
                    .text_sm()
                    .text_color(muted_foreground)
                    .child("No plugins found in this directory."),
            );
        }

        for entry in &entries {
            content = content.child(self.render_entry(entry, cx));
        }

        for (index, (path, message)) in problems.iter().enumerate() {
            let label = path.as_ref().map_or_else(
                || format!("Couldn't read a plugin manifest: {message}"),
                |path| format!("Couldn't read {path}: {message}"),
            );
            content = content.child(
                div()
                    .id(format!("plugin-problem-{index}"))
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(label.clone())
                    .v_flex()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(danger)
                    .child(label),
            );
        }

        content.child(
            div()
                .id("plugins-grant-note")
                .test_support()
                .aria_label(
                    "Approval grants exactly the entries above; only non-secret session variables are ambient.",
                )
                .v_flex()
                .gap_1()
                .text_xs()
                .text_color(muted_foreground)
                .child("Approval grants exactly the entries above. A grant that is not listed is not given.")
                .child(
                    "The runtime also exposes a fixed list of non-secret session variables \
                     (home, locale, paths) to every plugin without a request.",
                ),
        )
    }
}
