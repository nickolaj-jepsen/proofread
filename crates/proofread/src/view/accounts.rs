use proofread_extensions::{AccountNews, ForgeFailure, ForgeFailureKind, Standing};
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
        self.extensions
            .update(cx, |host, cx| host.end_forge_account_attempts(cx));
    }

    pub(super) fn follow_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let news = self
            .extensions
            .update(cx, |host, _| host.take_forge_account_news());
        let Some(news) = news else {
            return;
        };
        let provider = news.provider().to_owned();
        if matches!(news, AccountNews::Known(_)) {
            // What the limit stopped tells whether it is gone.
            self.reread_for_account(&provider, cx);
            return;
        }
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

    fn reread_for_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        self.retry_resume_for_account(provider, cx);
        self.extensions
            .update(cx, |host, cx| host.retry_forge_for_account(provider, cx));
        self.read_shown_forge_file(cx);
    }

    /// What was read without an account stays, but for the threads.
    fn retry_for_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        self.reread_for_account(provider, cx);
        let opened = self.extensions.read(cx).forge_opened_address();
        if opened.is_none_or(|(of, _)| of != provider) {
            return;
        }
        self.reread_threads_with_the_account(cx);
        if self.submission_needs_an_account(cx) {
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext};
    use proofread_extensions::ExtensionSources;
    use proofread_github_standin::{GitHub, PrFile, PullRequest};

    use super::*;

    const TOKEN: &str = "ghp_exampleAccessToken0123456789";

    fn address(number: u64) -> String {
        format!("https://github.com/octo/proofread/pull/{number}")
    }

    fn github() -> GitHub {
        let pull = |number| PullRequest {
            owner: "octo",
            repo: "proofread",
            number,
            title: "Add the pull request reader",
            body: None,
            base_ref: "main",
            base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
            head_ref: "pr-reader",
            head_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
            merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
            files: vec![PrFile {
                path: "src/lib.rs",
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn two() {}\n"),
            }],
        };
        GitHub::serving([pull(12), pull(13)]).with_account(TOKEN, "ada")
    }

    /// A window whose settings are open for the review of number 12.
    struct Finishing {
        root: tempfile::TempDir,
        handle: AnyWindowHandle,
        view: Entity<Proofread>,
    }

    impl Finishing {
        async fn at(cx: &mut TestAppContext, github: &GitHub) -> Self {
            cx.executor().allow_parking();
            let root = tempfile::tempdir().expect("a temporary directory");
            let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
            let sources =
                ExtensionSources::at(root.path().join("plugins"), root.path().join("data"))
                    .with_bundled_dir(bundled)
                    .with_forge_api_base("github", github.url());
            cx.update(crate::init);
            let opening = cx.update(|cx| crate::open_without_state_directory(sources, cx));
            let (handle, view) = opening.await.expect("the window opens");
            let this = Self { root, handle, view };
            this.change(cx, |view, window, cx| {
                assert!(view.submit_pull_request(address(12), window, cx));
            });
            this.until(cx, |view, cx| {
                view.extensions.read(cx).forge_reviews().is_some()
            });
            this.change(cx, |view, window, cx| {
                view.open_account_of_review(AccountTask::Finish, window, cx);
                assert!(view.settings.is_some() && view.errand.is_some());
            });
            this
        }

        fn change(
            &self,
            cx: &mut TestAppContext,
            run: impl FnOnce(&mut Proofread, &mut Window, &mut Context<Proofread>),
        ) {
            cx.update_window(self.handle, |_, window, cx| {
                self.view.update(cx, |view, cx| run(view, window, cx));
            })
            .expect("the window");
        }

        fn until(&self, cx: &mut TestAppContext, done: impl Fn(&Proofread, &App) -> bool) {
            for _ in 0..1_000 {
                cx.run_until_parked();
                let is_done = cx
                    .update_window(self.handle, |_, window, cx| {
                        window.render_frame(cx);
                        done(self.view.read(cx), cx)
                    })
                    .expect("the window");
                if is_done {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("it did not come");
        }

        fn hand_over_the_token(&self, cx: &mut TestAppContext) {
            self.change(cx, |view, _, cx| {
                view.extensions
                    .update(cx, |host, cx| host.enter_forge_account("github", TOKEN, cx))
                    .expect("a token");
            });
        }

        fn keeps_a_token(&self) -> bool {
            self.root.path().join("data/accounts/github.token").exists()
        }
    }

    #[gpui_kit::test]
    async fn another_review_closes_the_settings_and_ends_the_check_in_them(
        cx: &mut TestAppContext,
    ) {
        let github = github();
        let finishing = Finishing::at(cx, &github).await;
        github.delay_account(TOKEN, Duration::from_millis(300));
        finishing.hand_over_the_token(cx);
        // Waiting here for the test's own tasks would wait for the answer too.
        cx.update_window(finishing.handle, |_, window, cx| window.render_frame(cx))
            .expect("the window");
        let host = cx.update(|cx| finishing.view.read(cx).extensions.clone());
        finishing.change(cx, |view, window, cx| {
            assert!(host.read(cx).forge_account("github").checking.is_some());
            assert!(view.submit_pull_request(address(13), window, cx));
            assert!(view.settings.is_none() && view.errand.is_none());
            assert!(host.read(cx).forge_account("github").checking.is_none());
        });
        finishing.until(cx, |view, cx| {
            view.extensions.read(cx).forge_reviews().is_some()
        });
        for _ in 0..50 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        finishing.until(cx, |view, cx| {
            assert!(view.settings.is_none() && !view.finish_is_open(cx));
            true
        });
        assert!(!finishing.keeps_a_token());
    }

    #[gpui_kit::test]
    async fn a_task_of_another_visit_is_not_gone_back_to(cx: &mut TestAppContext) {
        let github = github();
        let finishing = Finishing::at(cx, &github).await;
        finishing.change(cx, |view, _, _| view.visit += 1);
        finishing.hand_over_the_token(cx);
        finishing.until(cx, |view, cx| {
            let account = view.extensions.read(cx).forge_account("github");
            account.record.is_some() && view.errand.is_none()
        });
        finishing.until(cx, |view, cx| {
            assert!(view.settings.is_some(), "the settings stay where they are");
            assert!(!view.finish_is_open(cx));
            true
        });
        assert!(finishing.keeps_a_token());
    }
}
