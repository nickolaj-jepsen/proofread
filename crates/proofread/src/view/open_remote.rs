//! The "Remote repository" form: a host and an absolute path on it.
//!
//! The two fields are checked here, as the command line's address is, before
//! anything is read: a host that ssh would take for an option, or a path that
//! is not absolute, is refused beside the fields and opens nothing. A good pair
//! is read through the host layer like any other repository, and the form
//! stays open, with its input, until the repository opens or the reviewer
//! leaves it.

use gpui_kit::Focusable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use proofread_remote_client::{Alias, RemoteLocation};

use super::open_repository::OpenOrigin;
use super::*;
use crate::host::RepositoryLocation;

/// The form's two fields and what it has to say.
pub(super) struct RemoteForm {
    host: Entity<InputState>,
    path: Entity<InputState>,
    problem: Option<String>,
    /// The repository is being read: the form takes no second submission.
    opening: bool,
    _subscriptions: [Subscription; 2],
}

impl Proofread {
    /// Ask for a host and a path on it.
    pub(super) fn open_remote_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("devbox"));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("/home/me/project"));
        let edited = |field: &Entity<InputState>, cx: &mut Context<Self>, window: &mut Window| {
            cx.subscribe_in(field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(form) = &mut this.remote
                    && form.problem.take().is_some()
                {
                    window.refresh();
                    cx.notify();
                }
            })
        };
        let subscriptions = [edited(&host, cx, window), edited(&path, cx, window)];
        self.remote = Some(RemoteForm {
            host: host.clone(),
            path,
            problem: None,
            opening: false,
            _subscriptions: subscriptions,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_remote_form(view, dialog, cx))
        });
        host.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn render_remote_form(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let Some(form) = &self.remote else {
            return dialog;
        };
        let owner = form.host.entity_id();
        let muted = cx.theme().muted_foreground;
        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            gpui_kit::base::v_flex()
                .gap_1()
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(muted)
                        .child(label),
                )
                .child(Input::new(input).id(id).aria_label(label))
        };
        let mut content = div()
            .id("proofread-remote")
            .test_support()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(field("proofread-remote-host", "Host", &form.host))
            .child(field(
                "proofread-remote-path",
                "Repository path",
                &form.path,
            ))
            .child(
                div()
                    .text_size(proofread_theme::SMALL)
                    .text_color(muted)
                    .child("The host is a name ssh knows, from your ssh configuration."),
            );
        if let Some(problem) = &form.problem {
            content = content.child(
                div()
                    .id("proofread-remote-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().danger)
                    .child(problem.clone()),
            );
        }
        let cancel = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                this.update(cx, |view, _| view.leave_remote_form());
            }
        };
        let confirm = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.submit_remote_form(window, cx));
            }
        };
        let footer = gpui_kit::base::h_flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("proofread-remote-cancel")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .on_click(cancel),
            )
            .child(
                Button::new("proofread-remote-open")
                    .small()
                    .outline()
                    .label("Open")
                    .disabled(form.opening)
                    .on_click(confirm),
            );
        let submit = this.clone();
        dialog
            .title("Open remote repository")
            .child(content)
            .footer(footer)
            .on_ok(move |_, window, cx| {
                submit.update(cx, |view, cx| view.submit_remote_form(window, cx));
                false
            })
            .on_close(move |_, _, cx| {
                this.update(cx, |view, _| {
                    if view
                        .remote
                        .as_ref()
                        .is_some_and(|form| form.host.entity_id() == owner)
                    {
                        view.leave_remote_form();
                    }
                });
            })
    }

    /// Drop the form, and the read it started if it is still under way.
    fn leave_remote_form(&mut self) {
        if self.remote.take().is_some_and(|form| form.opening) {
            self.opening_repository = None;
        }
    }

    /// Open what the fields name, or say beside them why it cannot be.
    fn submit_remote_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.remote else {
            return;
        };
        if form.opening {
            return;
        }
        let host = form.host.read(cx).value().trim().to_owned();
        let path = form.path.read(cx).value().trim().to_owned();
        let location = Alias::new(&host).and_then(|alias| RemoteLocation::new(alias, path));
        match location {
            Ok(remote) => {
                form.opening = true;
                form.problem = None;
                self.open_location_at(
                    RepositoryLocation::Remote(remote),
                    OpenOrigin::Form,
                    window,
                    cx,
                );
            }
            Err(problem) => {
                form.problem = Some(format!("The repository could not be opened: {problem}."));
                window.refresh();
                cx.notify();
            }
        }
    }

    /// The repository could not be opened: say why beside the fields, which
    /// keep what was typed.
    pub(super) fn remote_form_failed(
        &mut self,
        problem: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &mut self.remote {
            form.opening = false;
            form.problem = Some(problem);
        }
        window.refresh();
        cx.notify();
    }
}
