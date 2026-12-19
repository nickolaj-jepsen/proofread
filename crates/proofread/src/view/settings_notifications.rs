//! Which events the desktop is asked to show.

use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use proofread_preferences::{
    CHECK_PULL_REQUESTS, Key, NOTIFY_BRANCH, NOTIFY_PULL_REQUEST, NOTIFY_REVIEW_REQUESTS,
    NOTIFY_RUNS,
};

use super::settings_pages::{SettingsPages, headed, on_or_off, title_of};
use super::settings_plugins::alert;
use super::*;

const WHEN: &str = "Sent only while Proofread is open and you are in another window.";

impl SettingsPages {
    pub(super) fn notifications(&self, cx: &App) -> SettingPage {
        let checks = self.preferences.read(cx).get(&CHECK_PULL_REQUESTS);
        let switch = |id: &'static str, key: &Key<bool>, about: String| {
            let is_on = self.preferences.read(cx).get(key);
            self.row(id, key, about, on_or_off, self.switch(id, key, is_on), cx)
        };
        let requests = switch(
            "notify-review-requests",
            &NOTIFY_REVIEW_REQUESTS,
            "In the repository you have open. Needs an account.".to_owned(),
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
        let problem = self.notices.read(cx).problem().map(str::to_owned);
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
                .children(problem.clone().map(|problem| {
                    let problem = format!("No notification could be sent. {problem}");
                    alert("proofread-settings-notices-problem", problem, cx)
                }))
                .into_any_element()
        })
        .keywords(["Notifications"]);
        self.page("Notifications", IconName::Bell)
            .group(SettingGroup::new().item(when))
            .group(headed("Pull requests", vec![requests, pull_request]))
            .group(headed("On this computer", vec![branch, runs]))
    }
}
