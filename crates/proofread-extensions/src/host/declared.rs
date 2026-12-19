//! What `managed.json` says of the plugins: the folder each was installed from,
//! which counts as an approval of that folder, and where its secrets are.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::Context;
use proofread_preferences::DeclaredPlugin;

use super::{ExtensionHost, PluginOrigin};

impl ExtensionHost {
    /// For the start, before any plugin is loaded and anything is drawn.
    pub fn begin_with_declared(&mut self, declared: BTreeMap<String, DeclaredPlugin>) {
        self.declared = declared;
        self.find_installed_there();
        self.read_secrets();
        self.read_secret_files_now();
    }

    /// Takes up what is declared now. It loads nothing and stops nothing: what
    /// runs stays as it is until somebody says otherwise or Proofread closes.
    pub fn follow_declared(
        &mut self,
        declared: &BTreeMap<String, DeclaredPlugin>,
        cx: &mut Context<Self>,
    ) {
        if self.declared == *declared {
            return;
        }
        self.declared = declared.clone();
        // Whoever declares another folder has also put it in its place.
        self.find_plugins();
        self.read_secret_files(cx);
        cx.notify();
    }

    /// Compares where the links end: a link to another folder is another
    /// plugin, whatever id it has.
    pub(super) fn find_installed_there(&mut self) {
        let is_there = |id: &str, root: &Path| {
            let declared = self.declared.get(id).and_then(|it| it.folder.as_deref());
            let ends = declared.and_then(|declared| declared.canonicalize().ok());
            ends.is_some() && ends == root.canonicalize().ok()
        };
        let installed = self.entries.iter().filter(|entry| {
            entry.origin == PluginOrigin::Manual
                && entry.is_whole()
                && is_there(&entry.id, &entry.root)
        });
        self.installed_there = installed.map(|entry| entry.id.clone()).collect();
    }

    /// Whether the plugin is the folder that `managed.json` declares for it.
    pub(super) fn is_installed_there(&self, id: &str) -> bool {
        self.installed_there.contains(id)
    }

    /// The folder declared for the plugin, where the one that was found is
    /// another.
    pub fn declared_elsewhere(&self, id: &str) -> Option<&Path> {
        let entry = self.entry(id)?;
        let folder = self.declared.get(id)?.folder.as_deref()?;
        (entry.origin == PluginOrigin::Manual && entry.is_whole() && !self.is_installed_there(id))
            .then_some(folder)
    }

    /// Whether the plugin was loaded because it was declared, and no longer is.
    pub fn runs_undeclared(&self, id: &str) -> bool {
        self.running.get(id).is_some_and(|it| it.was_declared)
            && self.declared.get(id).is_none_or(|it| it.folder.is_none())
    }
}
