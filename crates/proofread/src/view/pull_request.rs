use proofread_extensions::{ForgeFailure, ForgeFailureKind};

use super::accounts::{AccountTask, account_advice};
use super::*;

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
                format!("{message} {}", account_advice(&failure)),
                &[ForgeAction::ConnectAccount],
            ),
            ForgeFailureKind::AccountRejected | ForgeFailureKind::AccountLimited => (
                "proofread-forge-account-rejected",
                format!("{message} {}", account_advice(&failure)),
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
                            this.open_account(
                                &provider,
                                Some(AccountTask::PullRequest),
                                window,
                                cx,
                            );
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
