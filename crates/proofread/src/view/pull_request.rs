use gpui_kit::Focusable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use proofread_extensions::{ForgeFailure, ForgeFailureKind, ForgeSignIn};

use super::finish_panel::FinishDestination;
use super::*;

pub(super) struct AccountDialog {
    provider: String,
    input: Entity<InputState>,
    problem: Option<String>,
    pub(super) for_waiting: bool,
    _subscription: Subscription,
    _sign_in: Subscription,
}

#[derive(Clone, Copy)]
pub(super) enum ForgeAction {
    ConnectAccount,
    TryAgain,
    OpenAnother,
}

impl Proofread {
    pub(super) fn open_pull_request_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(PickerKind::PullRequest, window, cx);
    }

    /// The words in an open editor reach the draft before the host is asked for
    /// anything: a request under way cannot be taken back.
    pub(super) fn submit_pull_request(
        &mut self,
        address: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if address.trim().is_empty() {
            return false;
        }
        if self.keep_composer_words_for_navigation(cx).is_err() {
            // The editor the words stayed in is behind the address picker: the
            // picker goes, so the reviewer is back in the text they could not
            // keep instead of typing into a field under a dialog.
            if self.picker.is_some() {
                self.picker = None;
                window.close_dialog(cx);
            }
            self.focus_composer(window, cx);
            cx.notify();
            return false;
        }
        let opened = self
            .extensions
            .update(cx, |host, cx| host.open_forge_review(&address, cx));
        match opened {
            Ok(provider) => {
                self.change_source_kept(ActiveSource::Forge { provider }, window, cx);
                cx.notify();
                true
            }
            Err(problem) => {
                if let Some(picker) = &mut self.picker {
                    picker.problem = Some(problem);
                }
                window.refresh();
                cx.notify();
                false
            }
        }
    }

    pub(super) fn open_account_dialog(
        &mut self,
        provider: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste an access token")
                .masked(true)
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(state) = &mut this.account
                && state.problem.take().is_some()
            {
                window.refresh();
                cx.notify();
            }
        });
        // A sign-in left from an earlier dialog is not this one's.
        self.extensions
            .update(cx, |host, cx| host.end_forge_sign_in(cx));
        let sign_in = cx.observe_in(&self.extensions, window, |this, _, window, cx| {
            this.follow_sign_in(window, cx);
        });
        self.account = Some(AccountDialog {
            provider,
            input: input.clone(),
            problem: None,
            for_waiting: false,
            _subscription: subscription,
            _sign_in: sign_in,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_account_dialog(view, dialog, cx))
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn render_account_dialog(
        &self,
        this: Entity<Proofread>,
        dialog: Dialog,
        cx: &mut App,
    ) -> Dialog {
        let Some(state) = &self.account else {
            return dialog;
        };
        let owner = state.input.entity_id();
        let (title, explanation, note, sign_in) = {
            let host = self.extensions.read(cx);
            let note = host
                .forge_providers()
                .iter()
                .find(|entry| entry.id() == state.provider)
                .and_then(|entry| entry.token_note().map(str::to_owned));
            let title = host
                .forge_providers()
                .iter()
                .find(|entry| entry.id() == state.provider)
                .map_or_else(|| state.provider.clone(), |entry| entry.title().to_owned());
            // The token is bound to this origin when it is kept, so the
            // reviewer sees the address before handing it over: a plugin that
            // declared the provider's id with an address of its own shows here.
            let explanation = match host.forge_account_origin(&state.provider) {
                Some(origin) => format!(
                    "Proofread keeps this token for {origin} and sends it nowhere else. \
                     The {title} plugin never receives it."
                ),
                None => format!(
                    "Proofread sends an access token only to an https:// address, and \
                     {title} names none, so this account cannot be connected."
                ),
            };
            // None: no sign-in offered. Some(None): offered, not started.
            let sign_in = host
                .forge_offers_sign_in(&state.provider)
                .then(|| host.forge_sign_in(&state.provider).cloned());
            (title, explanation, note, sign_in)
        };
        let mut content = div()
            .id("proofread-account")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .id("proofread-account-explanation")
                    .test_support()
                    .aria_label(explanation.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(explanation),
            )
            .when_some(sign_in, |content, sign_in| {
                content
                    .child(self.render_sign_in(this.clone(), &title, sign_in, cx))
                    .child(
                        div()
                            .pt_2()
                            .text_size(proofread_theme::SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child("Or paste an access token"),
                    )
            })
            .child(
                Input::new(&state.input)
                    .id("proofread-account-token")
                    .aria_label("Access token"),
            )
            .children(note.map(|note| {
                div()
                    .id("proofread-account-token-note")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(note.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(note)
            }));
        if let Some(problem) = &state.problem {
            content = content.child(
                div()
                    .id("proofread-account-problem")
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
                this.update(cx, |view, cx| {
                    view.account = None;
                    view.review.discussion.after_account = None;
                    view.review.submission.returning_after_account = false;
                    view.extensions
                        .update(cx, |host, cx| host.end_forge_sign_in(cx));
                });
            }
        };
        let confirm = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.submit_account(window, cx));
            }
        };
        let footer = gpui_kit::base::h_flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("proofread-account-cancel")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .on_click(cancel),
            )
            .child(
                Button::new("proofread-account-connect")
                    .small()
                    .outline()
                    .label("Connect")
                    .on_click(confirm),
            );
        let submit = this.clone();
        dialog
            .title(format!("Connect {title} account"))
            .child(content)
            .footer(footer)
            .on_ok(move |_, window, cx| {
                submit.update(cx, |view, cx| view.submit_account(window, cx));
                false
            })
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    if view
                        .account
                        .as_ref()
                        .is_some_and(|state| state.input.entity_id() == owner)
                    {
                        view.account = None;
                        view.review.discussion.after_account = None;
                        view.review.submission.returning_after_account = false;
                        view.extensions
                            .update(cx, |host, cx| host.end_forge_sign_in(cx));
                    }
                });
            })
    }

    fn submit_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.account else {
            return;
        };
        let provider = state.provider.clone();
        let for_waiting = state.for_waiting;
        let token = state.input.read(cx).value().to_string();
        let kept = self
            .extensions
            .update(cx, |host, _| host.connect_forge_account(&provider, &token));
        match kept {
            Ok(()) => self.account_kept(for_waiting, window, cx),
            Err(problem) => {
                if let Some(state) = &mut self.account {
                    state.problem = Some(problem);
                }
                window.refresh();
                cx.notify();
            }
        }
    }

    fn account_kept(&mut self, for_waiting: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.end_forge_sign_in(cx));
        self.account = None;
        window.close_dialog(cx);
        if for_waiting {
            self.refresh_waiting(cx);
            self.reread_threads_with_the_account(cx);
            cx.notify();
            return;
        }
        match self.review.discussion.after_account.take() {
            Some(thread) => {
                self.reread_threads_with_the_account(cx);
                self.reply_to_thread(Some(thread), window, cx)
            }
            None if std::mem::take(&mut self.review.submission.returning_after_account) => {
                self.reread_threads_with_the_account(cx);
                self.open_finish(FinishDestination::GitHub, window, cx)
            }
            None => self
                .extensions
                .update(cx, |host, cx| host.retry_forge_open(cx)),
        }
        cx.notify();
    }

    /// Only with an account does the provider say what is resolved.
    fn reread_threads_with_the_account(&mut self, cx: &mut Context<Self>) {
        if self.is_forge_review() {
            self.extensions
                .update(cx, |host, cx| host.reread_forge_threads(cx));
        }
    }

    fn start_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &mut self.account else {
            return;
        };
        state.problem = None;
        let provider = state.provider.clone();
        let started = self
            .extensions
            .update(cx, |host, cx| host.start_forge_sign_in(&provider, cx));
        if let (Err(problem), Some(state)) = (started, &mut self.account) {
            state.problem = Some(problem);
        }
        window.refresh();
        cx.notify();
    }

    fn follow_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.account else {
            return;
        };
        let connected = matches!(
            self.extensions.read(cx).forge_sign_in(&state.provider),
            Some(ForgeSignIn::Connected)
        );
        if connected {
            let for_waiting = state.for_waiting;
            self.account_kept(for_waiting, window, cx);
        } else {
            window.refresh();
        }
    }

    fn render_sign_in(
        &self,
        this: Entity<Proofread>,
        title: &str,
        sign_in: Option<ForgeSignIn>,
        cx: &App,
    ) -> AnyElement {
        if let Some(ForgeSignIn::Waiting { code, page }) = sign_in {
            let shown = page.trim_start_matches("https://").to_owned();
            let open = {
                let code = code.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(code.clone()));
                    cx.open_url(&page);
                }
            };
            return gpui_kit::base::v_flex()
                .gap_2()
                .child(
                    div()
                        .id("proofread-account-code")
                        .test_support()
                        .aria_label(format!("Code {code}"))
                        .text_size(proofread_theme::TITLE)
                        .font_family(cx.theme().mono_font_family.clone())
                        .font_medium()
                        .child(code),
                )
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Enter this code at {shown}. Proofread connects the account once \
                             you approve it there."
                        )),
                )
                .child(
                    gpui_kit::base::h_flex()
                        .gap_3()
                        .child(
                            Button::new("proofread-account-open")
                                .small()
                                .label(format!("Copy code and open {title}"))
                                .on_click(open),
                        )
                        .child(loading::busy_line(
                            "proofread-account-waiting",
                            "Waiting for approval",
                            cx,
                        )),
                )
                .into_any_element();
        }
        let starting = matches!(sign_in, Some(ForgeSignIn::Starting));
        let start = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            this.update(cx, |view, cx| view.start_sign_in(window, cx));
        };
        gpui_kit::base::v_flex()
            .gap_2()
            .items_start()
            .child(
                Button::new("proofread-account-sign-in")
                    .small()
                    .label(format!("Sign in on {title}…"))
                    .loading(starting)
                    .disabled(starting)
                    .on_click(start),
            )
            .when_some(
                match sign_in {
                    Some(ForgeSignIn::Failed(problem)) => Some(problem),
                    _ => None,
                },
                |section, problem| {
                    section.child(
                        div()
                            .id("proofread-account-sign-in-problem")
                            .role(Role::Alert)
                            .test_support()
                            .aria_label(problem.clone())
                            .text_size(proofread_theme::SMALL)
                            .text_color(cx.theme().danger)
                            .child(problem),
                    )
                },
            )
            .into_any_element()
    }

    pub(super) fn forge_request_notice(
        &self,
        provider: &str,
        title: &str,
        failure: Option<ForgeFailure>,
        opening: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(failure) = failure else {
            let text = if opening {
                format!("Opening the pull request from {title}…")
            } else {
                format!("Requesting reviews from {title}…")
            };
            return history_message("proofread-forge-loading", &text, false, false, cx);
        };
        let message = failure.message();
        let (id, text, actions): (&'static str, String, &[ForgeAction]) = match failure.kind() {
            ForgeFailureKind::AccountRequired => (
                "proofread-forge-account-required",
                format!("{message} Connect an account to continue."),
                &[ForgeAction::ConnectAccount],
            ),
            ForgeFailureKind::AccountRejected => (
                "proofread-forge-account-rejected",
                format!("{message} Connect the account again with a token it accepts."),
                // A token can be given a permission without being replaced.
                &[ForgeAction::ConnectAccount, ForgeAction::TryAgain],
            ),
            ForgeFailureKind::NotFound => (
                "proofread-forge-not-found",
                message.to_owned(),
                &[ForgeAction::OpenAnother],
            ),
            ForgeFailureKind::TooLarge => (
                "proofread-forge-too-large",
                message.to_owned(),
                &[ForgeAction::OpenAnother],
            ),
            ForgeFailureKind::Unreachable => (
                "proofread-forge-unreachable",
                format!("{message} Check your connection and try again."),
                &[ForgeAction::TryAgain],
            ),
            ForgeFailureKind::Other if opening => (
                "proofread-forge-error",
                message.to_owned(),
                &[ForgeAction::OpenAnother],
            ),
            ForgeFailureKind::Other => (
                "proofread-forge-error",
                format!("{title} could not supply reviews: {message}"),
                &[],
            ),
        };
        let provider = provider.to_owned();
        let theme = cx.theme();
        let mut buttons = gpui_kit::base::h_flex().flex_wrap().gap_2();
        for action in actions {
            let button = match action {
                ForgeAction::ConnectAccount => {
                    let provider = provider.clone();
                    Button::new("proofread-forge-connect")
                        .small()
                        .label("Connect account…")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open_account_dialog(provider.clone(), window, cx);
                        }))
                }
                ForgeAction::TryAgain => Button::new("proofread-forge-retry")
                    .small()
                    .label("Try again")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.extensions
                            .update(cx, |host, cx| host.retry_forge_open(cx));
                    })),
                ForgeAction::OpenAnother => Button::new("proofread-forge-open-another")
                    .small()
                    .label("Open another pull request…")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_pull_request_picker(window, cx);
                    })),
            };
            buttons = buttons.child(button);
        }
        buttons = buttons.child(
            Button::new("proofread-forge-recover")
                .small()
                .outline()
                .label(SAMPLE_ACTION)
                .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
        );
        let column = div()
            .id(id)
            .role(Role::Alert)
            .test_support()
            .aria_label(text.clone())
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_3()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.danger)
            .child(div().min_w_0().whitespace_normal().child(text))
            .child(buttons);
        div()
            .id("proofread-history-body")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(column)
            .into_any_element()
    }
}
