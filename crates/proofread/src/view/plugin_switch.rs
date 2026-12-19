use proofread_extensions::{
    PluginApproval, PluginFolder, PluginStatus, PluginTerms, Removal, Sending,
};
use proofread_preferences::{PluginSetting, SettingKind, plugin_on};
use proofread_workspace_store::{SavedReview, SavedSubject};

use super::settings_plugins::plugin_setting;
use super::*;
use crate::review_index::pull_number;

/// What is done to a plugin once the question about it is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PluginAsk {
    TurnOff,
    Reload,
    /// One that runs already, though no approval of it counts.
    Approve(PluginTerms),
    Withdraw,
    Remove(Removal),
}

impl PluginAsk {
    /// Asked and answered where its button is, at the end of the page.
    pub(super) fn is_at_the_end(&self) -> bool {
        matches!(self, PluginAsk::Withdraw | PluginAsk::Remove(_))
    }

    /// Whether the review it closes opens again by itself.
    fn loads_again(&self) -> bool {
        matches!(self, PluginAsk::Reload | PluginAsk::Approve(_))
    }

    pub(super) fn takes_away(&self) -> bool {
        !self.loads_again()
    }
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
    /// As a person asks, so it counts at once, also over `managed.json`.
    fn set_plugin_on(&self, id: &str, is_on: bool, cx: &mut Context<Self>) {
        self.preferences.update(cx, |preferences, cx| {
            preferences.set(&plugin_on(id), &is_on, cx);
            preferences.apply_plugin_switch(id);
        });
    }

    fn plugin_ids(&self, cx: &App) -> Vec<String> {
        let entries = self.extensions.read(cx).entries().iter();
        entries.map(|entry| entry.id().to_owned()).collect()
    }

    /// The switches as they are count as followed: what they let run is loaded.
    pub(super) fn begin_to_follow_plugin_switches(&mut self, cx: &mut Context<Self>) {
        let ids = self.plugin_ids(cx);
        self.preferences
            .update(cx, |it, _| it.follow_plugin_switches(&ids));
    }

    /// What `managed.json` says of the plugins now is known, and nothing is
    /// loaded or stopped for it.
    pub(super) fn follow_declared_plugins(&self, cx: &mut Context<Self>) {
        let layers = self.preferences.read(cx).layers();
        let declared = layers.declared_plugins().clone();
        self.extensions
            .update(cx, |host, cx| host.follow_declared(&declared, cx));
    }

    /// Makes what runs agree with the switches that changed in
    /// `preferences.json`. A plugin that was on and is not loaded waits to be
    /// asked for.
    pub(super) fn follow_plugin_switches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.plugin_ids(cx);
        let turned_on = self
            .preferences
            .update(cx, |it, _| it.follow_plugin_switches(&ids));
        for id in turned_on {
            self.load_unless_loaded(&id, window, cx);
        }
        self.stop_unused_plugins(cx);
    }

    fn load_unless_loaded(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions.update(cx, |host, cx| {
            if host.status(id) == PluginStatus::NotLoaded && host.may_run(id) {
                host.load(id, window, cx);
            }
        });
    }

    /// Stops what is off and runs on. What the open review needs is not taken
    /// from it unasked, so it stops once the review no longer does.
    pub(super) fn stop_unused_plugins(&mut self, cx: &mut Context<Self>) {
        let stopping: Vec<String> = {
            let host = self.extensions.read(cx);
            let preferences = self.preferences.read(cx);
            let off = host.entries().iter().map(|entry| entry.id()).filter(|id| {
                host.status(id) != PluginStatus::NotLoaded && !preferences.plugin_runs(id)
            });
            off.filter(|id| self.plugin_use(id, cx).is_none())
                .map(str::to_owned)
                .collect()
        };
        for id in stopping {
            self.extensions.update(cx, |host, cx| host.unload(&id, cx));
        }
    }

    pub(super) fn turn_plugin_on(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_plugin_question(cx);
        self.set_plugin_on(id, true, cx);
        self.load_unless_loaded(id, window, cx);
    }

    /// Puts the switch back to what the files say of it.
    pub(super) fn undo_plugin_switch(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layers = self.preferences.read(cx).layers();
        if layers.standing(&plugin_on(id)).declared {
            self.turn_plugin_on(id, window, cx);
        } else {
            self.ask_about_plugin(id, PluginAsk::TurnOff, window, cx);
        }
    }

    /// One question can stand at a time, so what has to be asked comes last and
    /// the others of that kind stay as they are.
    pub(super) fn undo_plugin_switches(
        &mut self,
        ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layers = self.preferences.read(cx).layers();
        let (asks, at_once): (Vec<&String>, Vec<&String>) = ids.iter().partition(|id| {
            !layers.standing(&plugin_on(id)).declared && !self.plugin_use(id, cx).is_none()
        });
        for id in at_once.into_iter().chain(asks.into_iter().take(1)) {
            self.undo_plugin_switch(id, window, cx);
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
        // Asked for by a person, so it also counts where its switch waits.
        self.preferences
            .update(cx, |it, _| it.apply_plugin_switch(id));
        self.extensions
            .update(cx, |host, cx| host.load(id, window, cx));
    }

    /// Reads the folder and its data in the background, and then asks, if the
    /// person is still there to be asked.
    pub(super) fn ask_to_remove_plugin(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pages) = self.settings.as_ref().map(|open| open.pages.clone()) else {
            return;
        };
        let look = self.extensions.read(cx).look_at_removal(id);
        pages.update(cx, |pages, cx| pages.look_at_plugin_folder(id, cx));
        let id = id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx.background_spawn(async move { look() }).await;
            this.update_in(cx, |this, window, cx| {
                let is_open = this.settings.as_ref().map(|open| &open.pages) == Some(&pages);
                if !is_open || !pages.update(cx, |pages, cx| pages.looked_at_plugin_folder(&id, cx))
                {
                    return;
                }
                match found {
                    Ok(removal) => {
                        this.ask_about_plugin(&id, PluginAsk::Remove(removal), window, cx)
                    }
                    Err(why) => {
                        let why = format!("It cannot be removed here. {why}");
                        this.say_of_plugin(&id, why, true, window, cx);
                    }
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
            self.forget_plugin_question(cx);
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

    fn say_of_plugin(
        &mut self,
        id: &str,
        problem: String,
        at_the_end: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.is_none() {
            self.open_settings(Some(plugin_setting(id)), window, cx);
        }
        if let Some(open) = &self.settings {
            open.pages.update(cx, |pages, cx| {
                pages.say_of_plugin(id, problem, at_the_end, cx);
            });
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
        let refused = self.extensions.update(cx, |host, cx| match &ask {
            PluginAsk::Approve(terms) if !host.still_asks(id, terms, cx) => Some(
                "It has changed since this page showed it. Look at what it asks for now before \
                 you approve it."
                    .to_owned(),
            ),
            PluginAsk::Reload if !host.is_loadable_again(id, cx) => Some(
                "What is in its folder now cannot be loaded, so it was left running as it is."
                    .to_owned(),
            ),
            // `managed.json` can have declared it while the question stood.
            PluginAsk::Withdraw if host.approval(id) == PluginApproval::Declared => {
                Some("managed.json approves it now, so there is nothing to withdraw.".to_owned())
            }
            PluginAsk::Remove(removal) => host
                .check_removal(id, removal)
                .err()
                .map(|why| format!("It was not removed. {why}")),
            _ => None,
        });
        let closes = self.shows_provider_of(id, cx);
        let refused = refused.or_else(|| {
            let is_kept = self.keep_composer_words(cx).is_ok()
                && (!closes || self.review.discussion.replies.keep());
            (!is_kept).then(|| {
                "What you are writing could not be saved, so the plugin was left as it is."
                    .to_owned()
            })
        });
        if let Some(why) = refused {
            return self.say_of_plugin(id, why, ask.is_at_the_end(), window, cx);
        }
        let open = closes.then(|| self.current_saved_review(cx));
        if open.is_some() {
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_submission(cx));
        }
        self.extensions.update(cx, |host, cx| match &ask {
            PluginAsk::TurnOff | PluginAsk::Reload | PluginAsk::Approve(_) => host.unload(id, cx),
            PluginAsk::Withdraw => host.withdraw_approval(id, cx),
            PluginAsk::Remove(removal) => host.remove(id, removal.clone(), cx),
        });
        if let Some(saved) = open {
            self.set_review_aside(saved, cx);
        }
        match ask {
            // Withdrawn is kept as off too, so that it is not asked about again.
            PluginAsk::TurnOff | PluginAsk::Withdraw => self.set_plugin_on(id, false, cx),
            PluginAsk::Reload => {
                self.extensions
                    .update(cx, |host, cx| host.load(id, window, cx));
            }
            PluginAsk::Approve(terms) => {
                self.set_plugin_on(id, true, cx);
                self.extensions.update(cx, |host, cx| {
                    host.approve(id, &terms, window, cx);
                });
            }
            PluginAsk::Remove(_) => self
                .preferences
                .update(cx, |preferences, cx| preferences.forget_plugin(id, cx)),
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
        if self.keep_composer_words(cx).is_ok() && self.review.discussion.replies.keep() {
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
        // What other plugins do for the review ends with it.
        let closes = self.shows_provider_of(id, cx);
        if review.is_none() && closes {
            stops.push("The reviews it lists, or the one it is opening, close.".to_owned());
        }
        for analyzer in self.review.analyzers.running_of((!closes).then_some(id)) {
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
        if let Some(action) = action.filter(|action| closes || is_action(&action.key)) {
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

    /// Names what was chosen on the plugin's page and goes with it.
    fn chosen_settings(&self, id: &str, cx: &App) -> Option<String> {
        let layers = self.preferences.read(cx).layers();
        let saved = layers.saved_plugin_settings(id);
        if saved.is_empty() || layers.is_read_only() {
            return None;
        }
        let host = self.extensions.read(cx);
        let entry = host.entries().iter().find(|entry| entry.id() == id)?;
        let declared = entry.settings().settings().iter();
        let mut named: Vec<&str> = declared
            .filter(|setting| saved.contains(&setting.key()))
            .map(PluginSetting::title)
            .collect();
        let is_declared = |key: &&&str| entry.settings().setting(key).is_some();
        if saved.iter().filter(is_declared).count() < saved.len() {
            named.push("what older versions left");
        }
        Some(format!("Its settings: {}", named.join(", ")))
    }

    /// Names what is kept secret for the plugin: what was found when its folder
    /// was looked at, and what was entered since. A file that `managed.json`
    /// names is not deleted.
    fn kept_secrets(&self, id: &str, removal: &Removal, cx: &App) -> Option<String> {
        let host = self.extensions.read(cx);
        let entry = host.entries().iter().find(|entry| entry.id() == id)?;
        let declared = entry.settings();
        let is_kept = |key: &str| {
            let standing = host.secret(id, key);
            removal.secrets().iter().any(|kept| kept == key)
                || standing
                    .file
                    .map_or(standing.is_set, |file| file.has_entered)
        };
        let mut named: Vec<&str> = declared
            .settings()
            .iter()
            .filter(|setting| *setting.kind() == SettingKind::Secret && is_kept(setting.key()))
            .map(PluginSetting::title)
            .collect();
        let is_secret = |key: &String| {
            let setting = declared.setting(key);
            setting.is_some_and(|setting| *setting.kind() == SettingKind::Secret)
        };
        let has_older = !removal.secrets().iter().all(is_secret);
        if has_older {
            named.push("what older versions asked for");
        }
        if named.is_empty() {
            return None;
        }
        let names = named.join(", ");
        Some(if named.len() > 1 || has_older {
            format!(
                "Its secrets: {names}. They still work at their service until you revoke them there"
            )
        } else {
            format!("Its secret: {names}. It still works at its service until you revoke it there")
        })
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
            PluginAsk::Approve(_) => "Approve and load",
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
                PluginAsk::Reload | PluginAsk::Approve(_) => {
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
                deleted(
                    removal,
                    self.chosen_settings(id, cx),
                    self.kept_secrets(id, removal, cx),
                )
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
                PluginAsk::Approve(_) => "Approve and load",
                PluginAsk::Withdraw => "Withdraw approval",
                PluginAsk::Remove(_) => "Remove plugin",
            },
            ask,
        }
    }
}

fn deleted(removal: &Removal, settings: Option<String>, secrets: Option<String>) -> Vec<String> {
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
        settings,
        secrets,
        data,
        Some("Your approval, and whether it is on".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn bytes(size: u64) -> String {
    if size < 1000 {
        return format!("{size} bytes");
    }
    let (unit, of) = [(1_000, "KB"), (1_000_000, "MB"), (1_000_000_000, "GB")]
        .into_iter()
        .rfind(|(unit, _)| size >= *unit)
        .unwrap_or((1_000, "KB"));
    let tenths = (size + unit / 20) / (unit / 10);
    if tenths < 100 {
        format!("{}.{} {of}", tenths / 10, tenths % 10)
    } else {
        format!("{} {of}", (size + unit / 2) / unit)
    }
}

#[cfg(test)]
mod tests {
    use super::bytes;

    #[test]
    fn a_size_is_told_in_the_unit_it_has_few_of() {
        assert_eq!(bytes(0), "0 bytes");
        assert_eq!(bytes(999), "999 bytes");
        assert_eq!(bytes(1_000), "1.0 KB");
        assert_eq!(bytes(4_160), "4.2 KB");
        assert_eq!(bytes(9_960), "10 KB");
        assert_eq!(bytes(12_400), "12 KB");
        assert_eq!(bytes(1_000_001), "1.0 MB");
        assert_eq!(bytes(221_000_000), "221 MB");
    }
}
