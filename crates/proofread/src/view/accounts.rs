use proofread_extensions::{ForgeFailure, ForgeFailureKind, ForgeSubmission, Standing};
use proofread_review_discussion::ThreadId;

use super::finish_panel::FinishDestination;
use super::settings_accounts::{AccountReason, account_setting};
use super::*;
use crate::review_index::pull_number;

/// What an account is wanted for, and so what to go back to with one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AccountTask {
    PullRequest,
    Resume,
    Waiting,
    Threads,
    Act,
    Reply(ThreadId),
    Finish,
}

pub(super) struct AccountErrand {
    provider: String,
    /// The visit the task belongs to: with another review on screen there is
    /// nothing to go back to.
    visit: u64,
    task: AccountTask,
}

impl Proofread {
    /// The settings at a provider's account. With a task they say what the
    /// account is for, and the task goes on once there is one.
    pub(super) fn open_account(
        &mut self,
        provider: &str,
        task: Option<AccountTask>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reason = task.as_ref().map(|task| self.account_reason(task, cx));
        self.open_settings(Some(account_setting(provider)), window, cx);
        let Some(open) = &self.settings else {
            return;
        };
        open.pages
            .update(cx, |pages, cx| pages.say_why(provider, reason, cx));
        self.errand = task.map(|task| AccountErrand {
            provider: provider.to_owned(),
            visit: self.visit,
            task,
        });
    }

    pub(super) fn open_account_of_review(
        &mut self,
        task: AccountTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = self.extensions.read(cx).forge_opened_address();
        if let Some((provider, _)) = opened {
            self.open_account(&provider, Some(task), window, cx);
        }
    }

    fn account_reason(&self, task: &AccountTask, cx: &App) -> AccountReason {
        let review = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .and_then(|(_, address)| pull_number(&address).map(|number| format!("#{number}")))
            .unwrap_or_else(|| "the pull request".to_owned());
        let closes = "This closes by itself once you are connected.";
        let (title, about) = match task {
            AccountTask::PullRequest => (format!("Connect to open {review}"), closes.to_owned()),
            AccountTask::Resume => (
                format!("Connect to reopen {review}"),
                format!("Your findings for it are kept. {closes}"),
            ),
            AccountTask::Waiting => (
                "Connect to see the pull requests waiting for your review".to_owned(),
                closes.to_owned(),
            ),
            AccountTask::Threads => (
                format!("Connect to read the threads of {review}"),
                closes.to_owned(),
            ),
            AccountTask::Act => (
                format!("Connect to react and to resolve threads in {review}"),
                format!("Nothing was changed there. {closes} Then choose it again."),
            ),
            AccountTask::Reply(_) => (
                format!("Connect to reply in {review}"),
                format!("Your reply is kept, and is not sent by itself. {closes}"),
            ),
            AccountTask::Finish => (
                format!("Connect to send your review of {review}"),
                format!(
                    "Your summary, verdict and findings are kept, and nothing is sent by \
                     itself. {closes}"
                ),
            ),
        };
        AccountReason { title, about }
    }

    /// The one end of a sign-in and of a token that is being checked: neither
    /// may keep a token, or bring anything up, after the settings that asked.
    pub(super) fn end_account_attempt(&mut self, cx: &mut Context<Self>) {
        self.errand = None;
        self.extensions.update(cx, |host, cx| {
            host.end_forge_sign_in(cx);
            host.end_forge_account_check(cx);
        });
    }

    pub(super) fn follow_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connected = self
            .extensions
            .update(cx, |host, _| host.take_connected_forge_account());
        let Some(provider) = connected else {
            return;
        };
        self.retry_for_account(&provider, cx);
        let errand = self.errand.take_if(|errand| errand.provider == provider);
        let Some(errand) = errand else {
            return;
        };
        if errand.visit != self.visit {
            if let Some(open) = &self.settings {
                open.pages
                    .update(cx, |pages, cx| pages.say_why(&provider, None, cx));
            }
            return;
        }
        self.close_settings(window, cx);
        match errand.task {
            AccountTask::Finish => {
                self.open_finish(FinishDestination::GitHub, window, cx);
                self.prepare_again(cx);
            }
            AccountTask::Reply(thread) => self.return_to_reply(thread, window, cx),
            AccountTask::Waiting => self.open_picker(PickerKind::Reviews, window, cx),
            AccountTask::PullRequest
            | AccountTask::Resume
            | AccountTask::Threads
            | AccountTask::Act => {}
        }
        cx.notify();
    }

    /// What was read without an account stays, but for the threads.
    fn retry_for_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        self.retry_resume_for_account(provider, cx);
        self.extensions
            .update(cx, |host, cx| host.retry_forge_for_account(provider, cx));
        let opened = self.extensions.read(cx).forge_opened_address();
        if opened.is_none_or(|(of, _)| of != provider) {
            return;
        }
        self.reread_threads_with_the_account(cx);
        let failed = matches!(
            self.extensions.read(cx).forge_submission(),
            Some(ForgeSubmission::Failed(failure)) if needs_an_account(&failure)
        );
        if failed {
            self.prepare_again(cx);
        }
    }

    /// Only with an account does the provider say what is resolved.
    fn reread_threads_with_the_account(&mut self, cx: &mut Context<Self>) {
        if self.is_forge_review() {
            self.extensions
                .update(cx, |host, cx| host.reread_forge_threads(cx));
        }
    }

    /// Whether the forge refuses the account of the review on screen.
    pub(super) fn account_is_refused(&self, cx: &App) -> bool {
        let host = self.extensions.read(cx);
        host.forge_opened_address().is_some_and(|(provider, _)| {
            host.forge_account(&provider)
                .record
                .is_some_and(|record| record.standing == Standing::Refused)
        })
    }
}

pub(super) fn needs_an_account(failure: &ForgeFailure) -> bool {
    failure.kind().is_about_the_account()
}

/// What to do about an account the forge does not take for this.
pub(super) fn account_advice(failure: &ForgeFailure) -> &'static str {
    match failure.kind() {
        ForgeFailureKind::AccountRequired => "Connect an account to continue.",
        ForgeFailureKind::AccountLimited => {
            "Give the token what it lacks and try again, or connect another account."
        }
        _ => "Connect the account again with a token it accepts.",
    }
}
