use proofread_extensions::{PluginFolder, PluginStatus, Removal, Sending};
use proofread_preferences::plugin_on;
use proofread_workspace_store::{SavedReview, SavedSubject};

use super::settings_plugins::plugin_setting;
use super::*;
use crate::review_index::pull_number;

/// What is done to a plugin once the question about it is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PluginAsk {
    TurnOff,
    Reload,
    Withdraw,
    Remove(Removal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PluginQuestion {
    pub(super) id: String,
    pub(super) ask: PluginAsk,
    pub(super) title: String,
    pub(super) about: String,
    /// What is deleted, one thing each.
    pub(super) goes: Vec<String>,
    /// What has to end first.
    pub(super) blocked: Option<&'static str>,
    pub(super) yes: &'static str,
}

/// What stops with a plugin.
#[derive(Default)]
struct PluginUse {
    sending: Option<Sending>,
    /// The pull request that is open through it.
    review: Option<String>,
    stops: Vec<String>,
}

impl PluginUse {
    fn is_none(&self) -> bool {
        self.sending.is_none() && self.review.is_none() && self.stops.is_empty()
    }
}

impl Proofread {
    pub(super) fn plugin_is_on(&self, id: &str, cx: &App) -> bool {
        self.preferences.read(cx).get(&plugin_on(id))
    }

    fn set_plugin_on(&self, id: &str, is_on: bool, cx: &mut Context<Self>) {
        self.preferences.update(cx, |preferences, cx| {
            preferences.set(&plugin_on(id), &is_on, cx);
        });
    }

    /// Makes what runs agree with the switches, wherever they were changed.
    /// What the open review needs is not taken from it unasked.
    pub(super) fn follow_plugin_switches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known: Vec<(String, PluginStatus, bool)> = {
            let host = self.extensions.read(cx);
            let entries = host.entries().iter();
            entries
                .map(|entry| {
                    let id = entry.id();
                    (id.to_owned(), host.status(id), host.may_run(id))
                })
                .collect()
        };
        for (id, status, may_run) in known {
            match (self.plugin_is_on(&id, cx), status) {
                (true, PluginStatus::NotLoaded) if may_run => {
                    self.extensions
                        .update(cx, |host, cx| host.load(&id, window, cx));
                }
                (false, PluginStatus::Loaded) if !self.plugin_use(&id, cx).is_none() => {}
                (false, PluginStatus::Loaded | PluginStatus::Failed) => {
                    self.extensions.update(cx, |host, cx| host.unload(&id, cx));
                }
                _ => {}
            }
        }
    }

    pub(super) fn turn_plugin_on(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_plugin_question(cx);
        self.set_plugin_on(id, true, cx);
        self.follow_plugin_switches(window, cx);
    }

    pub(super) fn approve_plugin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_plugin_question(cx);
        let terms = {
            let mut entries = self.extensions.read(cx).entries().iter();
            entries.find(|it| it.id() == id).and_then(|it| it.terms())
        };
        let Some(terms) = terms else {
            return;
        };
        self.extensions
            .update(cx, |host, cx| host.approve(id, &terms, window, cx));
        if !self.plugin_is_on(id, cx) {
            self.set_plugin_on(id, true, cx);
        }
    }

    /// Kept as off, so that it is not asked about again at the next start.
    pub(super) fn deny_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.set_plugin_on(id, false, cx);
    }

    pub(super) fn load_plugin_again(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extensions
            .update(cx, |host, cx| host.load(id, window, cx));
    }

    /// Reads the folder and its data in the background, and then asks.
    pub(super) fn ask_to_remove_plugin(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let look = self.extensions.read(cx).look_at_removal(id);
        let id = id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx.background_spawn(async move { look() }).await;
            this.update_in(cx, |this, window, cx| match found {
                Ok(removal) => this.ask_about_plugin(&id, PluginAsk::Remove(removal), window, cx),
                Err(why) => {
                    this.say_of_plugin(&id, format!("It cannot be removed here. {why}"), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Does it at once where nothing is lost by it, and asks on the plugin's
    /// page where something is.
    pub(super) fn ask_about_plugin(
        &mut self,
        id: &str,
        ask: PluginAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let use_of = self.plugin_use(id, cx);
        if use_of.is_none() && !matches!(ask, PluginAsk::Remove(_)) {
            self.carry_out_for_plugin(id, ask, window, cx);
            return;
        }
        let question = self.plugin_question(id, ask, use_of, cx);
        if self.settings.is_none() {
            self.open_settings(Some(plugin_setting(id)), window, cx);
        }
        if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.ask_of_plugin(question, cx));
        }
    }

    /// The review can have changed while the question stood: then it is asked
    /// again in its new words.
    pub(super) fn answer_plugin_question(
        &mut self,
        question: &PluginQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = question.id.clone();
        let use_of = self.plugin_use(&id, cx);
        let now = self.plugin_question(&id, question.ask.clone(), use_of, cx);
        if now == *question && now.blocked.is_none() {
            self.forget_plugin_question(cx);
            self.carry_out_for_plugin(&id, now.ask, window, cx);
        } else if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.ask_of_plugin(now, cx));
        }
    }

    /// Keeps the words of an open question true.
    pub(super) fn refresh_plugin_question(&mut self, cx: &mut Context<Self>) {
        let Some(asked) = self
            .settings
            .as_ref()
            .and_then(|open| open.pages.read(cx).plugin_question().cloned())
        else {
            return;
        };
        let use_of = self.plugin_use(&asked.id, cx);
        let now = self.plugin_question(&asked.id, asked.ask.clone(), use_of, cx);
        if now != asked
            && let Some(open) = &self.settings
        {
            open.pages
                .update(cx, |pages, cx| pages.reword_plugin_question(now, cx));
        }
    }

    pub(super) fn forget_plugin_question(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.forget_plugin_question(cx));
        }
    }

    fn say_of_plugin(&self, id: &str, problem: String, cx: &mut Context<Self>) {
        if let Some(open) = &self.settings {
            open.pages
                .update(cx, |pages, cx| pages.say_of_plugin(id, problem, cx));
        }
    }

    fn carry_out_for_plugin(
        &mut self,
        id: &str,
        ask: PluginAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.extensions.read(cx).sending_through(id).is_some() {
            return;
        }
        if self.keep_composer_words(cx).is_err() {
            let why = "What you are writing could not be saved, so the plugin was left as it is.";
            return self.say_of_plugin(id, why.to_owned(), cx);
        }
        let open = self
            .shows_provider_of(id, cx)
            .then(|| self.current_saved_review(cx));
        if open.is_some() {
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_submission(cx));
        }
        self.extensions.update(cx, |host, cx| match &ask {
            PluginAsk::TurnOff | PluginAsk::Reload => host.unload(id, cx),
            PluginAsk::Withdraw => host.withdraw_approval(id, cx),
            PluginAsk::Remove(removal) => host.remove(id, removal.clone(), cx),
        });
        if let Some(saved) = open {
            self.set_review_aside(saved, cx);
        }
        match ask {
            PluginAsk::TurnOff => self.set_plugin_on(id, false, cx),
            PluginAsk::Reload => {
                self.extensions
                    .update(cx, |host, cx| host.load(id, window, cx));
            }
            PluginAsk::Withdraw => {}
            PluginAsk::Remove(_) => self.preferences.update(cx, |preferences, cx| {
                preferences.reset(&plugin_on(id), cx);
            }),
        }
    }

    /// The review waits, as one that was open when Proofread closed does, for
    /// its provider to be there again. Without one, the list of reviews says
    /// what became of its provider.
    fn set_review_aside(&mut self, saved: Option<SavedReview>, cx: &mut Context<Self>) {
        self.cancel_update();
        self.extensions
            .update(cx, |host, cx| host.clear_comparison(cx));
        self.attach_destination(None, cx);
        self.detail.update(cx, |detail, cx| detail.detach(cx));
        self.selected = None;
        let Some(saved) = saved else {
            self.note_review(cx);
            cx.notify();
            return;
        };
        self.begin_resume(saved, None, cx);
        if self.local.read(cx).summary().is_some() {
            self.enter_source(ActiveSource::Local, None, cx);
        } else {
            self.active = None;
            self.review.leave_source();
            self.note_review(cx);
        }
        cx.notify();
    }

    /// A provider can also go without a question, when its plugin does not load
    /// again.
    pub(super) fn set_aside_review_without_provider(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveSource::Forge { provider }) = &self.active else {
            return;
        };
        if self.selected.is_none() && !self.is_resuming() {
            return;
        }
        let providers = self.extensions.read(cx).forge_providers();
        if providers.iter().any(|entry| entry.id() == provider) {
            return;
        }
        let saved = self
            .review
            .committed_review
            .clone()
            .filter(|review| matches!(review.subject(), SavedSubject::PullRequest(_)));
        // What cannot be kept stays on screen, with the reason beside it.
        if self.keep_composer_words(cx).is_ok() {
            self.set_review_aside(saved, cx);
        }
    }

    fn shows_provider_of(&self, id: &str, cx: &App) -> bool {
        let Some(ActiveSource::Forge { provider }) = &self.active else {
            return false;
        };
        self.extensions.read(cx).plugin_of_provider(provider) == Some(id)
    }

    /// The name of the open pull request, if there is one to come back to.
    fn shown_pull_request_of(&self, id: &str, cx: &App) -> Option<String> {
        let saved = self
            .shows_provider_of(id, cx)
            .then(|| self.current_saved_review(cx))??;
        let SavedSubject::PullRequest(pull) = saved.subject() else {
            return None;
        };
        let number = pull_number(&pull.address).map(|number| format!("#{number}"));
        Some(number.unwrap_or_default())
    }

    fn plugin_use(&self, id: &str, cx: &App) -> PluginUse {
        let host = self.extensions.read(cx);
        let mut stops = Vec::new();
        let review = self.shown_pull_request_of(id, cx);
        if review.is_none() && self.shows_provider_of(id, cx) {
            stops.push("The reviews it lists, or the one it is opening, close.".to_owned());
        }
        for analyzer in self.review.analyzers.running_of(id) {
            stops.push(format!("{analyzer} stops, and adds nothing."));
        }
        if host.comparing_plugin().as_deref() == Some(id) {
            stops.push("The change is shown as text again.".to_owned());
        }
        if self.review.selected_group.is_some() && host.grouping_plugin().as_deref() == Some(id) {
            stops.push("The group of changes you are in closes.".to_owned());
        }
        let filter = self.review.file_filter.active.as_ref();
        let is_filter = |key: &str| {
            let filters = host.file_filters();
            let mut its = filters.iter().filter(|it| it.plugin() == id);
            its.any(|it| it.key() == key)
        };
        if filter.is_some_and(|filter| is_filter(&filter.key)) {
            stops.push("Every file is listed again.".to_owned());
        }
        let is_action = |key: &str| {
            let actions = host.finding_actions();
            let mut its = actions.iter().filter(|it| it.plugin() == id);
            its.any(|it| it.key() == key)
        };
        let action = self.review.action.pending.as_ref();
        if let Some(action) = action.filter(|action| is_action(&action.key)) {
            stops.push(format!("{} stops, and changes nothing.", action.title));
        }
        if self.shown_handoff_plugin(cx).as_deref() == Some(id) {
            stops.push("The handoff you are preparing cannot be written with it.".to_owned());
        }
        if host.connects_through(id) {
            stops.push("The account you are connecting is not connected.".to_owned());
        }
        PluginUse {
            sending: host.sending_through(id),
            review,
            stops,
        }
    }

    fn plugin_question(
        &self,
        id: &str,
        ask: PluginAsk,
        use_of: PluginUse,
        cx: &App,
    ) -> PluginQuestion {
        let host = self.extensions.read(cx);
        let name = host.plugin_name(id);
        let verb = match &ask {
            PluginAsk::TurnOff => "Turn off",
            PluginAsk::Reload => "Reload",
            PluginAsk::Withdraw => "Withdraw the approval of",
            PluginAsk::Remove(_) => "Remove",
        };
        let mut title = format!("{verb} {name}");
        let mut about = Vec::new();
        if let Some(review) = &use_of.review {
            let (pull, it) = if review.is_empty() {
                ("the pull request", "it")
            } else {
                (review.as_str(), review.as_str())
            };
            let again = match &ask {
                PluginAsk::Reload => {
                    title.push_str(&format!(" and open {pull} again"));
                    about.push(
                        "The pull request you have open closes while the plugin loads again."
                            .to_owned(),
                    );
                    "where you are."
                }
                _ => {
                    title.push_str(&format!(" and close {pull}"));
                    about.push("The pull request you have open needs this plugin.".to_owned());
                    match &ask {
                        PluginAsk::Withdraw => "when you approve the plugin again.",
                        PluginAsk::Remove(_) => "if you install the plugin again.",
                        _ => "when you turn it back on.",
                    }
                }
            };
            about.push(format!(
                "Your findings and drafts are kept, and {it} opens again {again}"
            ));
        }
        about.extend(use_of.stops);
        let goes = match &ask {
            PluginAsk::Remove(removal) => {
                about.push("This is deleted and cannot be brought back:".to_owned());
                deleted(removal)
            }
            _ => Vec::new(),
        };
        PluginQuestion {
            id: id.to_owned(),
            title: format!("{title}?"),
            about: about.join(" "),
            goes,
            blocked: use_of.sending.map(|sending| match sending {
                Sending::Review => "A review is being sent through it. Wait until that is done.",
                Sending::Reply => "A reply is being sent through it. Wait until that is done.",
                Sending::Act => {
                    "A change to a thread is being sent through it. Wait until that is done."
                }
            }),
            yes: match &ask {
                PluginAsk::TurnOff => "Turn off",
                PluginAsk::Reload => "Reload",
                PluginAsk::Withdraw => "Withdraw approval",
                PluginAsk::Remove(_) => "Remove plugin",
            },
            ask,
        }
    }
}

fn deleted(removal: &Removal) -> Vec<String> {
    let path = removal.path().display();
    let folder = match removal.folder() {
        PluginFolder::Own => format!("Its folder, {path}"),
        PluginFolder::Link { to } => format!(
            "The link {path}. The folder it leads to, {}, stays",
            to.display()
        ),
    };
    let data = removal
        .data_size()
        .map(|size| format!("What it saved, {}", bytes(size)));
    [
        Some(folder),
        data,
        Some("Your approval, and whether it is on".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn bytes(size: u64) -> String {
    const UNITS: [&str; 4] = ["bytes", "KB", "MB", "GB"];
    let mut unit = 0;
    let mut left = size;
    while left >= 1000 && unit < UNITS.len() - 1 {
        left = left.div_ceil(1000);
        unit += 1;
    }
    format!("{left} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::bytes;

    #[test]
    fn a_size_is_told_in_the_unit_it_has_few_of() {
        assert_eq!(bytes(0), "0 bytes");
        assert_eq!(bytes(999), "999 bytes");
        assert_eq!(bytes(4_100), "5 KB");
        assert_eq!(bytes(221_000_000), "221 MB");
    }
}
