//! What a person enters for a plugin to keep secret, as the host keeps it, and
//! what `managed.json` names a file for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use gpui_kit::{AppContext as _, Context, Task};
use proofread_preferences::{PluginSetting, SettingKind};

use super::{ExtensionHost, PluginEntry};
use crate::orphans::OrphanLook;
use crate::secret_files::Places;
use crate::secrets::{Place, Secret, SecretStanding};

#[derive(Default)]
pub(super) struct SecretFileReads {
    work: Option<Task<()>>,
    is_stale: bool,
}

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

    /// Finds and deletes what is kept for a plugin that is gone. One that
    /// `managed.json` installs is not, wherever its folder is now.
    pub fn look_for_orphaned_secrets(&self) -> Option<OrphanLook> {
        let entries = self.entries.iter().map(|entry| &entry.id);
        let known = entries.chain(self.declared.keys()).cloned().collect();
        let bundled = self.sources.bundled_dir();
        let directories = bundled.into_iter().chain([self.sources.plugin_dir()]);
        Some(OrphanLook {
            directories: directories.map(Path::to_owned).collect(),
            files: self.secrets.files.clone()?,
            known,
        })
    }

    fn place_of(&self, id: &str, key: &str) -> Result<Place, String> {
        if self.is_removing(id) {
            return Err("The plugin is being removed.".to_owned());
        }
        if self.secrets.is_from_file(&(id.to_owned(), key.to_owned())) {
            return Err("It is read from a file that managed.json names.".to_owned());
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
        let places: BTreeSet<Place> = self.entries.iter().flat_map(of_entry).collect();
        let plugins = self.entries.iter().map(|entry| entry.id.as_str());
        let paths = places.iter().filter_map(|(id, key)| {
            let declared = self.declared.get(id)?;
            // They are for the folder that is declared, if one is, and not for
            // another plugin that has its id.
            if declared.folder.is_some() && !self.is_installed_there(id) {
                return None;
            }
            let path = declared.secret_files.get(key)?;
            Some(((id.clone(), key.clone()), path.clone()))
        });
        self.secrets.point_to_files(paths.collect());
        self.secrets.read(plugins, places);
    }

    /// For the start, when nothing is drawn yet and a plugin may want its
    /// secret while it loads.
    pub(super) fn read_secret_files_now(&mut self) {
        let read = read_files(&Places::from_environment(), self.secrets.paths());
        self.secrets.take_up_files(read);
    }

    /// Reads the files that `managed.json` names again, in the background.
    pub fn read_secret_files(&mut self, cx: &mut Context<Self>) {
        self.secret_reads.is_stale = true;
        self.start_secret_reads(cx);
    }

    fn start_secret_reads(&mut self, cx: &mut Context<Self>) {
        let reads = &mut self.secret_reads;
        if reads.work.is_some() || !std::mem::take(&mut reads.is_stale) {
            return;
        }
        let paths = self.secrets.paths();
        if paths.is_empty() {
            return;
        }
        reads.work = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move { read_files(&Places::from_environment(), paths) })
                .await;
            this.update(cx, |this, cx| {
                this.secret_reads.work = None;
                if this.secrets.take_up_files(read) {
                    this.refresh_settings(cx);
                    cx.notify();
                }
                this.start_secret_reads(cx);
            })
            .ok();
        }));
    }

    pub(super) fn secrets_of(&self, id: &str) -> BTreeMap<String, Secret> {
        self.secrets.of(id)
    }
}

fn read_files(
    places: &Places,
    paths: Vec<(Place, String)>,
) -> Vec<(Place, String, Result<Secret, String>)> {
    let read = paths.into_iter().map(|(place, path)| {
        let secret = places.read(&path);
        (place, path, secret)
    });
    read.collect()
}
