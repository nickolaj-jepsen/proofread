use proofread_extensions::SettingSource;
use proofread_generated::Generated;
use proofread_preferences::{
    COVERAGE, GENERATED_FILES, SettingKind, THEME, UNCHANGED_LINES, WRAP_LINES,
};

use super::open_repository::expand_home;
use super::*;

/// Where the plugins get the values of their settings: a folder in full, as
/// they do not know what `~` is.
pub(super) fn setting_source(preferences: &Entity<AppPreferences>) -> SettingSource {
    let preferences = preferences.downgrade();
    Rc::new(move |plugins, cx| {
        let values = preferences.update(cx, |it, cx| it.plugin_values(plugins, cx));
        let mut values = values.unwrap_or_default();
        for plugin in plugins {
            let Some(values) = values.get_mut(plugin.id()) else {
                continue;
            };
            let settings = plugin.settings().settings().iter();
            for setting in settings.filter(|it| *it.kind() == SettingKind::Folder) {
                if let Some(value) = values.get_mut(setting.key())
                    && let Some(folder) = value.as_str().map(expand_home)
                    && let Some(folder) = folder.to_str()
                {
                    *value = folder.into();
                }
            }
        }
        values
    })
}

impl Proofread {
    /// Runs on every change to a setting, so each takes effect at once.
    pub(super) fn apply_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let theme = crate::preferences::appearance(preferences.get(&THEME));
        let text = preferences.text();
        let mode = preferences.get(&COVERAGE);
        proofread_theme::set_appearance(theme, window, cx);
        text.apply(cx);
        self.follow_handoff_format(cx);
        self.follow_plugin_settings(cx);
        if self.review.coverage.set_mode(mode) {
            self.sync_coverage(cx);
        }
        self.apply_reading_preferences(cx);
        self.follow_notice_switches(cx);
        self.look_for_file(false, cx);
        if self.handoff_is_stale(cx) {
            self.advance_handoff(window, cx);
        }
        cx.notify();
    }

    /// A plugin that runs reads what is set now, and one that was found or
    /// updated has its settings known.
    pub(super) fn follow_plugin_settings(&self, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.refresh_settings(cx));
    }

    pub(super) fn apply_reading_preferences(&mut self, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let wrap = preferences.get(&WRAP_LINES);
        let lines = preferences.get(&UNCHANGED_LINES).count();
        let generated = Generated::with(&preferences.get(&GENERATED_FILES));
        if let Some(page) = self.page() {
            page.update(cx, |page, cx| page.set_wrap(wrap, cx));
        }
        self.detail.update(cx, |detail, cx| {
            detail.set_wrap(wrap, cx);
            detail.set_context_lines(lines, cx);
            detail.set_generated(generated, cx);
        });
    }
}
