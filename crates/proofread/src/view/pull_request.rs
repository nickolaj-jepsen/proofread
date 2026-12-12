//! Opening a pull request from its address, and connecting the account a
//! private one needs.
//!
//! The address is asked for in the workspace's picker; the account has its own
//! small dialog. They never talk to
//! a forge: the address goes to the extension host, which hands it to the
//! provider that opens links from that host, and the access token goes to the
//! host, which keeps it. The provider's answer comes back as the same review
//! data every source supplies, so the history, the metadata band and the
//! reading workspace are the ones every review uses.

use gpui_kit::Focusable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use proofread_extensions::{ForgeFailure, ForgeFailureKind};

use super::*;

/// The account dialog: the provider being connected and the token field.
pub(super) struct AccountDialog {
    provider: String,
    input: Entity<InputState>,
    problem: Option<String>,
    /// The dialog was opened from the sidebar's waiting list, which is read
    /// again once the account is kept; no pull request is opened again.
    pub(super) for_waiting: bool,
    _subscription: Subscription,
}

/// What a forge notice offers the reviewer to do next.
#[derive(Clone, Copy)]
pub(super) enum ForgeAction {
    ConnectAccount,
    TryAgain,
    OpenAnother,
}

impl Proofread {
    /// Ask for a pull request address and open it, in the same picker as every
    /// other choice of what to review.
    ///
    /// Enter and the Review button reach the same command, and the picker stays
    /// open with its reason when the address cannot be opened.
    pub(super) fn open_pull_request_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(PickerKind::PullRequest, window, cx);
    }

    /// Hand the typed address to the extension host.
    ///
    /// Returns whether the review on screen was left for the address. The words
    /// in an open editor reach the draft before the host is asked for anything:
    /// a request under way cannot be taken back, and words that cannot be kept
    /// leave the address dialog, the review and the keyboard as they were.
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
                // The review that was on screen is taken down like any visit's:
                // the words are already with its draft, so only what belonged to
                // it goes, and the forge source is entered with its own inputs.
                // The reset happens before the source is entered, so the plugin
                // offer that belongs to the pull request is the one that stays.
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

    /// Ask for the access token the provider's account needs.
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
        self.account = Some(AccountDialog {
            provider,
            input: input.clone(),
            problem: None,
            for_waiting: false,
            _subscription: subscription,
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
        let (title, explanation) = {
            let host = self.extensions.read(cx);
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
            (title, explanation)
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
            .child(
                Input::new(&state.input)
                    .id("proofread-account-token")
                    .aria_label("Access token"),
            );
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
                this.update(cx, |view, _| {
                    view.account = None;
                    view.review.discussion.after_account = None;
                    view.review.submission.returning_after_account = false;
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
                this.update(cx, |view, _| {
                    if view
                        .account
                        .as_ref()
                        .is_some_and(|state| state.input.entity_id() == owner)
                    {
                        view.account = None;
                        view.review.discussion.after_account = None;
                        view.review.submission.returning_after_account = false;
                    }
                });
            })
    }

    /// Give the typed token to the extension host and open the address again.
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
            Ok(()) => {
                self.account = None;
                window.close_dialog(cx);
                // An account connected for a reply leads back to that reply,
                // with the words the reviewer had written; the pull request
                // itself is not opened again.
                if for_waiting {
                    self.refresh_waiting(cx);
                    cx.notify();
                    return;
                }
                match self.review.discussion.after_account.take() {
                    Some(thread) => self.reply_to_thread(Some(thread), window, cx),
                    // An account connected from the Finish review panel leads
                    // back to it, with the verdict and summary that were
                    // there; the pull request is already open.
                    None if std::mem::take(&mut self.review.submission.returning_after_account) => {
                        self.open_submission(window, cx)
                    }
                    None => self
                        .extensions
                        .update(cx, |host, cx| host.retry_forge_open(cx)),
                }
                cx.notify();
            }
            Err(problem) => {
                if let Some(state) = &mut self.account {
                    state.problem = Some(problem);
                }
                window.refresh();
                cx.notify();
            }
        }
    }

    /// The history region's notice for a forge request that has not produced a
    /// review: waiting, or why it ended, with what the reviewer can do next.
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
                &[ForgeAction::ConnectAccount],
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
