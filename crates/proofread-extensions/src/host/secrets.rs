//! What a person enters for a plugin to keep secret, as the host keeps it.

use std::collections::BTreeMap;

use gpui_kit::Context;
use proofread_preferences::{PluginSetting, SettingKind};

use super::{ExtensionHost, PluginEntry};
use crate::secrets::{Place, Secret, SecretStanding};

impl ExtensionHost {
    /// Whether one is kept, which is all that is told of it.
    pub fn secret(&self, id: &str, key: &str) -> SecretStanding {
        self.secrets.standing(&(id.to_owned(), key.to_owned()))
    }

    /// Keeps a secret from now on. The plugin reads it once it is saved.
    pub fn enter_secret(
        &mut self,
        id: &str,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let place = self.place_of(id, key)?;
        self.secrets.enter(place, text)?;
        self.start_approval_work(cx);
        cx.notify();
        Ok(())
    }

    /// Also one that the plugin does not ask for any more.
    pub fn remove_secret(&mut self, id: &str, key: &str, cx: &mut Context<Self>) {
        let place = (id.to_owned(), key.to_owned());
        let is_kept = self.secrets.is_unasked(&place) && !self.is_removing(id);
        if is_kept || self.place_of(id, key).is_ok() {
            self.secrets.change(place, None);
            self.start_approval_work(cx);
            cx.notify();
        }
    }

    /// The keys of what is kept for a plugin that its folder does not ask for
    /// now.
    pub fn unasked_secrets(&self, id: &str) -> Vec<String> {
        self.secrets.unasked_of(id).map(str::to_owned).collect()
    }

    fn place_of(&self, id: &str, key: &str) -> Result<Place, String> {
        if self.is_removing(id) {
            return Err("The plugin is being removed.".to_owned());
        }
        self.entry(id)
            .and_then(|entry| entry.settings.setting(key))
            .filter(|setting| *setting.kind() == SettingKind::Secret)
            .map(|setting| (id.to_owned(), setting.key().to_owned()))
            .ok_or_else(|| "The plugin does not ask for it any more.".to_owned())
    }

    /// Reads again what is kept for the settings that are declared now.
    pub(super) fn read_secrets(&mut self) {
        let of_entry = |entry: &PluginEntry| {
            let is_secret = |setting: &&PluginSetting| *setting.kind() == SettingKind::Secret;
            let secrets = entry.settings.settings().iter().filter(is_secret);
            secrets
                .map(|setting| (entry.id.clone(), setting.key().to_owned()))
                .collect::<Vec<_>>()
        };
        let places = self.entries.iter().flat_map(of_entry).collect();
        let plugins = self.entries.iter().map(|entry| entry.id.as_str());
        self.secrets.read(plugins, places);
    }

    pub(super) fn secrets_of(&self, id: &str) -> BTreeMap<String, Secret> {
        self.secrets.of(id)
    }
}
