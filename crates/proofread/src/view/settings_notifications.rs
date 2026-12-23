//! Which events the desktop is asked to show.

use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use proofread_preferences::{
    CHECK_PULL_REQUESTS, Key, NOTIFY_BRANCH, NOTIFY_PULL_REQUEST, NOTIFY_REVIEW_REQUESTS,
    NOTIFY_RUNS,
};

use super::settings_pages::{SettingsPages, also, headed, on_or_off, title_of};
use super::settings_plugins::alert;
use super::*;
use crate::notices::Asking;

const PAGE: usize = 4;

const WHEN: &str = "Sent only while Proofread is open and you are in another window.";

impl SettingsPages {
    fn is_any_notice_on(&self, cx: &App) -> bool {
        let preferences = self.preferences.read(cx);
        [
            &NOTIFY_REVIEW_REQUESTS,
            &NOTIFY_PULL_REQUEST,
            &NOTIFY_BRANCH,
            &NOTIFY_RUNS,
        ]
        .into_iter()
        .any(|key| preferences.get(key))
    }

    /// The service can have come or gone since the page was last open.
    pub(super) fn look_for_shown_service(&mut self, cx: &mut Context<Self>) {
        let is_shown = self.state.read(cx).selected_index().page_ix == PAGE;
        let had_looked = std::mem::replace(&mut self.has_looked_for_service, is_shown);
        if is_shown && !had_looked && self.is_any_notice_on(cx) {
            self.notices
                .update(cx, |notices, cx| notices.look_for_service(cx));
        }
    }

    pub(super) fn notifications(&self, cx: &App) -> SettingPage {
        let checks = self.preferences.read(cx).get(&CHECK_PULL_REQUESTS);
        let switch = |id: &'static str, key: &Key<bool>, about: String| {
            let is_on = self.preferences.read(cx).get(key);
            let row = self.row(id, key, about, on_or_off, self.switch(id, key, is_on), cx);
            also(row, "notifications, notify me")
        };
        let requests = switch(
            "notify-review-requests",
            &NOTIFY_REVIEW_REQUESTS,
            match self.notices.read(cx).asking() {
                Asking::Goes => "In the repository you have open.",
                Asking::NoAccount => "Sends nothing until you connect an account, under Accounts.",
                Asking::Refused => {
                    "Sends nothing: the account was refused for this repository. See Accounts."
                }
            }
            .to_owned(),
        );
        let pull_request = switch(
            "notify-pull-request",
            &NOTIFY_PULL_REQUEST,
            if checks {
                String::new()
            } else {
                format!(
                    "Sends nothing while “{}” is off, under Reviewing.",
                    title_of("check-pull-requests")
                )
            },
        );
        let branch = switch(
            "notify-branch",
            &NOTIFY_BRANCH,
            "Also tells you when an agent has committed.".to_owned(),
        );
        let runs = switch("notify-runs", &NOTIFY_RUNS, String::new());
        let problem = self.notices.read(cx).problem();
        let problem = problem.filter(|_| self.is_any_notice_on(cx));
        let problem = problem.map(|problem| format!("Nothing can be sent: {problem}."));
        let when = SettingItem::render(move |_, _, cx| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id("proofread-settings-notified-when")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(WHEN)
                        .text_size(proofread_theme::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child(WHEN),
                )
                .children(
                    problem
                        .clone()
                        .map(|problem| alert("proofread-settings-notices-problem", problem, cx)),
                )
                .into_any_element()
        })
        .keywords(["Notifications"]);
        self.page("Notifications", IconName::Bell)
            .group(SettingGroup::new().item(when))
            .group(headed("Pull requests", vec![requests, pull_request]))
            .group(headed("On this computer", vec![branch, runs]))
    }
}
