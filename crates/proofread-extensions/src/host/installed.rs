//! Which plugins there are, and which of them may run.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Context, Task, Window};
use gpui_shell::plugin::{ManifestError, ManifestProblem, PluginManager, PluginManifest};
use proofread_preferences::PluginSettings;

use super::{ExtensionHost, ForgeSignIn, PluginEntry, PluginOrigin, PluginStatus};
use crate::approvals::{Approval, Approvals, ApprovalsFile};
use crate::authority::{Request, claimed_ids, find_folders};
use crate::forge::{ForgeCapability, ForgeSubmission, ForgeWrite};
use crate::removal::{Removal, delete_data, delete_folder, folder_of, size_of};
use crate::secrets::{self, SecretFiles};
use crate::sources::ExtensionSources;

/// More files than these are not looked at for a change.
const MAX_STAMPED: usize = 4096;

const REMOVED_THERE: &str = "managed.json declares it, so it is removed there.";

pub struct DiscoveryProblem {
    path: Option<PathBuf>,
    message: String,
}

impl DiscoveryProblem {
    pub(super) fn of(root: &Path, message: String) -> Self {
        Self {
            path: Some(root.to_owned()),
            message,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Whether a plugin may run, whatever its switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginApproval {
    /// It ships with Proofread.
    NotNeeded,
    /// It is the folder that `managed.json` says it was installed from.
    Declared,
    Waiting {
        /// Where the plugin with this id was when it was approved.
        approved_at: Option<PathBuf>,
    },
    Given {
        version: String,
        /// What it asks for beyond what was approved.
        new: Vec<Request>,
    },
}

/// What a person says yes to when they approve a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginTerms {
    pub(super) root: PathBuf,
    pub(super) requests: Vec<Request>,
    /// As they were shown: a secret goes by the name of its setting.
    pub(super) words: Vec<String>,
}

/// What a plugin asks a person to wait for before it is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sending {
    Review,
    Reply,
    /// A reaction, or a thread resolved or opened again.
    Act,
}

/// How a removal ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub id: String,
    pub name: String,
    /// What could not be deleted and why, in sentences.
    pub left: Vec<String>,
}

/// What a plugin was when it was loaded.
pub(super) struct Running {
    root: PathBuf,
    version: String,
    stamp: u64,
    pub(super) was_declared: bool,
}

#[derive(Default)]
pub(super) struct ApprovalState {
    file: Option<ApprovalsFile>,
    given: Approvals,
    /// Why the file could not be read.
    problem: Option<String>,
    unsaved: Approvals,
    saving: Approvals,
    /// Changes that stand only until Proofread closes, and why.
    unkept: Approvals,
    unkept_why: String,
    removals: Vec<(String, String, Removal)>,
    removing: BTreeSet<String>,
    removed: Option<Removed>,
    /// The one writer and deleter, so that no older state lands on a newer.
    work: Option<Task<()>>,
}

impl ApprovalState {
    pub(super) fn read(sources: &ExtensionSources) -> Self {
        let file = sources.data_home().map(ApprovalsFile::in_data_home);
        let mut state = Self {
            file,
            ..Self::default()
        };
        state.read_again();
        state
    }

    fn read_again(&mut self) {
        match self.file.as_ref().map(ApprovalsFile::read) {
            Some(Ok(given)) => {
                self.given = given;
                self.problem = None;
            }
            Some(Err(problem)) => {
                self.given.clear();
                self.problem = Some(problem);
            }
            None => {}
        }
    }

    fn of(&self, id: &str) -> Option<&Approval> {
        self.last_word(id)?.as_ref()
    }

    fn last_word(&self, id: &str) -> Option<&Option<Approval>> {
        [&self.unsaved, &self.saving, &self.unkept, &self.given]
            .into_iter()
            .find_map(|approvals| approvals.get(id))
    }
}

pub(super) struct Discovery {
    pub(super) entries: Vec<PluginEntry>,
    pub(super) problems: Vec<DiscoveryProblem>,
}

pub(super) fn discover(sources: &ExtensionSources, manager: &mut PluginManager) -> Discovery {
    let bundled = sources.bundled_dir();
    let mut folders = find_folders(bundled.into_iter().chain([sources.plugin_dir()]));
    // Also when the bundled plugin cannot be loaded itself.
    let reserved = bundled.map(claimed_ids).unwrap_or_default();
    let mut entries = Vec::new();
    let mut problems = Vec::new();
    for result in manager.discover() {
        match result {
            Ok(manifest) => {
                let folder = folders.remove(manifest.id());
                let (root, requests, settings) = match folder {
                    Some(folder) if folder.manifest == manifest => {
                        (folder.root, Some(folder.requests), folder.settings)
                    }
                    // It changed between the two readings.
                    Some(folder) => (folder.root, None, folder.settings),
                    None => (PathBuf::new(), None, PluginSettings::default()),
                };
                let is_bundled = bundled.is_some_and(|bundled| root.starts_with(bundled));
                if !is_bundled && reserved.contains(manifest.id()) {
                    let why = "its id is that of a plugin that comes with Proofread";
                    problems.push(DiscoveryProblem::of(&root, why.to_owned()));
                    continue;
                }
                let has_data = manager.data_dir(manifest.id()).exists();
                entries.push(PluginEntry {
                    settings,
                    ..entry_for(&manifest, is_bundled, root, requests, has_data)
                });
            }
            Err(error) => problems.push(problem_for(&error)),
        }
    }
    Discovery { entries, problems }
}

fn entry_for(
    manifest: &PluginManifest,
    is_bundled: bool,
    root: PathBuf,
    requests: Option<crate::authority::RequestedAuthority>,
    has_data: bool,
) -> PluginEntry {
    PluginEntry {
        id: manifest.id().to_owned(),
        name: manifest.name().to_owned(),
        version: manifest.version().to_owned(),
        origin: if is_bundled {
            PluginOrigin::Bundled
        } else {
            PluginOrigin::Manual
        },
        stamp: stamp(&root),
        root,
        requests,
        settings: PluginSettings::default(),
        has_data,
        is_missing: false,
        broken: None,
    }
}

fn problem_for(error: &ManifestError) -> DiscoveryProblem {
    DiscoveryProblem {
        path: error.path().map(Path::to_path_buf),
        message: match error.problem() {
            ManifestProblem::IncompatibleShellVersion { .. } => {
                "it needs a newer Proofread".to_owned()
            }
            problem => problem.to_string(),
        },
    }
}

/// Different once a file in the folder is: by its name, size and time. Also
/// once it links to another folder, as every file in the Nix store has the same
/// time.
fn stamp(root: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    root.canonicalize().ok().hash(&mut hasher);
    let mut folders = vec![root.to_owned()];
    let mut left = MAX_STAMPED;
    while let Some(folder) = folders.pop() {
        let mut inside: Vec<_> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        inside.sort_by_key(std::fs::DirEntry::file_name);
        for entry in inside {
            if left == 0 {
                return hasher.finish();
            }
            left -= 1;
            let Ok(found) = entry.metadata() else {
                continue;
            };
            entry.path().strip_prefix(root).ok().hash(&mut hasher);
            if found.is_dir() {
                folders.push(entry.path());
            } else {
                found.len().hash(&mut hasher);
                found.modified().ok().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

impl ExtensionHost {
    pub(super) fn entry(&self, id: &str) -> Option<&PluginEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Loads what runs without a question: the bundled plugins and the
    /// approved ones, unless they are off. Approval and switch are both known
    /// before any of their code runs.
    pub fn start(
        &mut self,
        is_on: impl Fn(&str) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let starting: Vec<String> = self
            .entries
            .iter()
            .map(|entry| entry.id.clone())
            .filter(|id| is_on(id) && self.may_run(id))
            .collect();
        for id in starting {
            if self.manager.plugin(&id).is_none() {
                self.load_found(&id, window, cx);
            }
        }
    }

    /// Whether the plugin runs without being asked about.
    pub fn may_run(&self, id: &str) -> bool {
        self.entry(id)
            .is_some_and(|entry| entry.requests.is_some() && entry.is_whole())
            && !self.approvals.removing.contains(id)
            && !matches!(self.approval(id), PluginApproval::Waiting { .. })
    }

    pub fn approval(&self, id: &str) -> PluginApproval {
        let Some(entry) = self.entry(id) else {
            return PluginApproval::Waiting { approved_at: None };
        };
        if entry.origin == PluginOrigin::Bundled {
            return PluginApproval::NotNeeded;
        }
        if self.is_installed_there(id) {
            return PluginApproval::Declared;
        }
        match self.approvals.of(id) {
            Some(approval) if approval.path == entry.root => PluginApproval::Given {
                version: approval.version.clone(),
                new: entry
                    .requests
                    .as_ref()
                    .map(|requests| requests.beyond(&approval.requests))
                    .unwrap_or_default(),
            },
            other => PluginApproval::Waiting {
                approved_at: other.map(|approval| approval.path.clone()),
            },
        }
    }

    /// Whether it is known that none of the plugin's code ran on this computer.
    /// The runtime makes a data folder for what it loads.
    pub fn has_never_run(&self, id: &str) -> bool {
        self.entry(id).is_some_and(|entry| !entry.has_data)
            && !self.has_run.contains(id)
            && self.approvals.problem.is_none()
            && self.approvals.last_word(id).is_none()
    }

    /// Finds the plugins again, and tells whether this one still is what a
    /// person was shown.
    pub fn still_asks(&mut self, id: &str, terms: &PluginTerms, cx: &mut Context<Self>) -> bool {
        self.find_plugins();
        cx.notify();
        self.entry(id).and_then(PluginEntry::terms).as_ref() == Some(terms)
    }

    /// Finds the plugins again, and tells whether this one may be loaded as it
    /// is in its folder now.
    pub fn is_loadable_again(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.find_plugins();
        cx.notify();
        self.may_run(id)
    }

    /// Lets an installed plugin run from now on, and loads it, if it is what a
    /// person was shown.
    pub fn approve(
        &mut self,
        id: &str,
        terms: &PluginTerms,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.approvals.removing.contains(id) || !self.still_asks(id, terms, cx) {
            return false;
        }
        self.keep_approval(id, cx);
        self.load_found(id, window, cx);
        true
    }

    /// Takes up what the plugin asks for now into its approval.
    pub fn accept_requests(&mut self, id: &str, cx: &mut Context<Self>) {
        if matches!(self.approval(id), PluginApproval::Given { .. }) {
            self.keep_approval(id, cx);
            cx.notify();
        }
    }

    fn keep_approval(&mut self, id: &str, cx: &mut Context<Self>) {
        let approval = self
            .entry(id)
            .filter(|entry| entry.origin.needs_approval() && entry.is_whole())
            .filter(|entry| !self.is_installed_there(&entry.id))
            .and_then(|entry| {
                Some(Approval {
                    path: entry.root.clone(),
                    version: entry.version.clone(),
                    requests: entry
                        .requests
                        .as_ref()?
                        .requests()
                        .iter()
                        .cloned()
                        .collect(),
                })
            });
        if let Some(approval) = approval {
            self.change_approval(id, Some(approval), cx);
        }
    }

    /// Stops the plugin; it does not run again unless it is approved again.
    pub fn withdraw_approval(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_installed_there(id) {
            return;
        }
        self.change_approval(id, None, cx);
        self.unload(id, cx);
    }

    fn change_approval(&mut self, id: &str, to: Option<Approval>, cx: &mut Context<Self>) {
        self.approvals.unkept.remove(id);
        self.approvals.unsaved.insert(id.to_owned(), to);
        self.start_approval_work(cx);
    }

    /// Why the approvals on disk count for nothing.
    pub fn approvals_problem(&self) -> Option<&str> {
        self.approvals.problem.as_deref()
    }

    /// Why what was last decided about the plugin's approval ends when
    /// Proofread closes.
    pub fn approval_not_kept(&self, id: &str) -> Option<&str> {
        self.approvals
            .unkept
            .contains_key(id)
            .then_some(self.approvals.unkept_why.as_str())
    }

    pub fn is_saving_approvals(&self) -> bool {
        self.approvals.work.is_some()
    }

    /// Starts the one task that writes and deletes what is kept of plugins.
    pub(super) fn start_approval_work(&mut self, cx: &mut Context<Self>) {
        let plugins = self.sources.plugin_dir().to_owned();
        let all_data = self.all_data();
        let state = &mut self.approvals;
        let has_work =
            !state.unsaved.is_empty() || !state.removals.is_empty() || self.secrets.is_to_save();
        if state.work.is_some() || !has_work {
            return;
        }
        let secrets = self.secrets.begin_to_save();
        let files = self.secrets.files.clone();
        let mut changes = std::mem::take(&mut state.unkept);
        changes.append(&mut state.unsaved);
        state.saving = changes.clone();
        let removals = std::mem::take(&mut state.removals);
        let file = state.file.clone();
        state.work = Some(cx.spawn(async move |this, cx| {
            let (saved, kept, removed) = cx
                .background_spawn(async move {
                    // The approval goes first: what is left of a folder must
                    // not run.
                    let saved = match file {
                        Some(file) => file.save(&changes),
                        None => Err("There is no folder to keep it in".to_owned()),
                    };
                    let kept = secrets::save(files.as_ref(), &secrets);
                    let removed: Vec<Removed> = removals
                        .into_iter()
                        .map(|(id, name, removal)| {
                            let mut left = carry_out(&plugins, all_data.as_deref(), &removal);
                            left.extend(files.as_ref().and_then(|files| secrets_left(files, &id)));
                            Removed { id, name, left }
                        })
                        .collect();
                    (saved, kept, removed)
                })
                .await;
            this.update(cx, |this, cx| {
                let is_changed = this.secrets.finish_saving(kept);
                this.finish_approval_work(saved, removed, cx);
                if is_changed {
                    this.refresh_settings(cx);
                }
            })
            .ok();
        }));
    }

    fn finish_approval_work(
        &mut self,
        saved: Result<Approvals, String>,
        removed: Vec<Removed>,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.approvals;
        state.work = None;
        let changes = std::mem::take(&mut state.saving);
        match saved {
            Ok(given) => {
                state.given = given;
                state.problem = None;
            }
            Err(why) => {
                state.unkept = changes;
                state.unkept_why = why;
            }
        }
        let has_removed = !removed.is_empty();
        for mut end in removed {
            state.removing.remove(&end.id);
            self.secrets.forget(&end.id);
            // It stays known as taken back: the file still approves it.
            if state.unkept.contains_key(&end.id) {
                end.left
                    .push(format!("Its approval: {}.", state.unkept_why));
            }
            state.removed = Some(end);
        }
        if has_removed {
            self.find_plugins();
        }
        self.start_approval_work(cx);
        cx.notify();
    }

    /// Finds plugins that are new, changed or gone. None of their code runs,
    /// and what is loaded stays as it is.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        if self.approvals.work.is_none() {
            self.approvals.read_again();
        }
        self.approvals.removed = None;
        self.find_plugins();
        self.read_secret_files(cx);
        cx.notify();
    }

    pub(super) fn find_plugins(&mut self) {
        let before = std::mem::take(&mut self.entries);
        let found = discover(&self.sources, &mut self.manager);
        self.entries = found.entries;
        self.problems = found.problems;
        self.find_installed_there();
        self.read_secrets();
        for mut entry in before {
            if self.manager.plugin(&entry.id).is_none() || self.entry(&entry.id).is_some() {
                continue;
            }
            let its = |problem: &DiscoveryProblem| {
                problem
                    .path()
                    .is_some_and(|path| path.parent() == Some(&entry.root))
            };
            let broken = self.problems.iter().position(its);
            entry.broken = broken.map(|at| self.problems.remove(at).message);
            entry.is_missing = entry.broken.is_none();
            self.entries.push(entry);
        }
        let entries = &self.entries;
        self.failures
            .retain(|id, _| entries.iter().any(|entry| entry.id == *id));
    }

    /// Whether what runs is no longer what is in the plugin's folder.
    pub fn is_changed(&self, id: &str) -> bool {
        let Some((entry, running)) = self.entry(id).zip(self.running.get(id)) else {
            return false;
        };
        entry.is_whole() && (entry.stamp != running.stamp || entry.root != running.root)
    }

    /// The version that runs, which a changed folder no longer tells.
    pub fn running_version(&self, id: &str) -> Option<&str> {
        self.running.get(id).map(|running| running.version.as_str())
    }

    /// Finds what removing the plugin would delete, or why it cannot be
    /// removed. It reads folders, so it is for the background.
    pub fn look_at_removal(
        &self,
        id: &str,
    ) -> impl FnOnce() -> Result<Removal, String> + Send + use<> {
        let path = self
            .entry(id)
            .filter(|entry| entry.origin == PluginOrigin::Manual)
            .map(|entry| entry.root.clone());
        let plugins = self.sources.plugin_dir().to_owned();
        let data = self.all_data().map(|all| all.join(id));
        let (files, id) = (self.secrets.files.clone(), id.to_owned());
        let is_declared = self.is_installed_there(&id);
        move || {
            let path = path.ok_or("It is part of Proofread.")?;
            if is_declared {
                return Err(REMOVED_THERE.to_owned());
            }
            let data = data.ok_or("There is no data folder.")?;
            let secrets = files.map_or_else(|| Ok(Vec::new()), |files| files.keys_of(&id));
            let secrets = secrets.map_err(|error| {
                format!("What is kept secret for it cannot be looked at: {error}.")
            })?;
            Ok(Removal {
                secrets,
                folder: folder_of(&plugins, &path)?,
                path,
                data_size: size_of(&data),
                data,
            })
        }
    }

    /// Why the plugin cannot be removed as it was looked at: what there is can
    /// have changed since.
    pub fn check_removal(&self, id: &str, removal: &Removal) -> Result<(), &'static str> {
        if self.is_installed_there(id) {
            return Err(REMOVED_THERE);
        }
        let is_it = self.entry(id).is_some_and(|entry| {
            entry.origin == PluginOrigin::Manual && entry.root == removal.path
        });
        is_it
            .then_some(())
            .ok_or("It is in another folder than the one that was looked at.")
    }

    /// Stops the plugin and deletes what `removal` names, and its approval.
    pub fn remove(&mut self, id: &str, removal: Removal, cx: &mut Context<Self>) {
        if self.check_removal(id, &removal).is_err() {
            return;
        }
        let Some(name) = self.entry(id).map(|entry| entry.name.clone()) else {
            return;
        };
        // It stays listed until its folder is gone.
        self.unload_plugin(id);
        self.refresh_loaded_view(cx);
        self.approvals.removed = None;
        self.approvals.removing.insert(id.to_owned());
        self.secrets.drop_changes_of(id);
        self.approvals.removals.push((id.to_owned(), name, removal));
        self.change_approval(id, None, cx);
        cx.notify();
    }

    pub fn is_removing(&self, id: &str) -> bool {
        self.approvals.removing.contains(id)
    }

    /// How the last removal ended.
    pub fn removed(&self) -> Option<&Removed> {
        self.approvals.removed.as_ref()
    }

    /// What is left of a plugin is told of until it is looked for again.
    pub fn forget_whole_removal(&mut self) {
        self.approvals
            .removed
            .take_if(|removed| removed.left.is_empty());
    }

    /// A sign-in or a token check that the plugin's forge runs.
    pub fn connects_through(&self, id: &str) -> bool {
        self.providers_of(id).iter().any(|provider| {
            matches!(
                self.forge_sign_in(provider),
                Some(ForgeSignIn::Starting | ForgeSignIn::Waiting { .. })
            ) || self.forge_account(provider).checking.is_some()
        })
    }

    pub fn providers_of(&self, id: &str) -> Vec<String> {
        self.forge
            .borrow()
            .providers()
            .iter()
            .filter(|provider| provider.plugin() == id)
            .map(|provider| provider.id().to_owned())
            .collect()
    }

    fn all_data(&self) -> Option<PathBuf> {
        Some(self.sources.data_home()?.join("gpui-shell/plugins"))
    }

    pub fn status(&self, id: &str) -> PluginStatus {
        if self.manager.plugin(id).is_some() {
            PluginStatus::Loaded
        } else if self.failures.contains_key(id) {
            PluginStatus::Failed
        } else {
            PluginStatus::NotLoaded
        }
    }

    /// Loads a plugin that may run as it is in its folder now, or loads it
    /// again.
    pub fn load(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.find_plugins();
        self.load_found(id, window, cx);
    }

    fn load_found(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.entry(id).is_some_and(|entry| entry.requests.is_none()) {
            let why = "what it asks for could not be read, so it was not loaded";
            return self.fail(id, why.to_owned());
        }
        if !self.may_run(id) {
            return;
        }
        let Some(runtime) = self.runtime.clone() else {
            let why = self
                .runtime_problem
                .clone()
                .unwrap_or_else(|| "the script runtime is unavailable".to_owned());
            return self.fail(id, why);
        };
        self.unload_plugin(id);

        let Some((name, running)) = self.entry(id).map(|entry| {
            let running = Running {
                root: entry.root.clone(),
                version: entry.version.clone(),
                stamp: entry.stamp,
                was_declared: self.is_installed_there(id),
            };
            (entry.name.clone(), running)
        }) else {
            return;
        };
        // The load session is what a contribution declared during this load is
        // bound to; module evaluation and the view's `init` run inside
        // `PluginManager::load`, before it returns.
        self.has_run.insert(id.to_owned());
        let settings = self.entry(id).map(|entry| entry.settings.clone());
        let values = self.setting_values(cx).remove(id).unwrap_or_default();
        let secrets = self.secrets_of(id);
        self.settings
            .borrow_mut()
            .begin_load(id, settings.unwrap_or_default(), values, secrets);
        self.bridge.borrow_mut().name_plugin(id, &name);
        self.bridge.borrow_mut().begin_load(id);
        self.bridge
            .borrow_mut()
            .viewers_mut()
            .begin_load(&running.root);
        self.forge.borrow_mut().begin_load(id);
        let result = self.manager.load(
            &runtime,
            id,
            // `may_run` said so, and the manager found only this one for the id.
            |_| true,
            window,
            cx,
        );
        self.settings.borrow_mut().finish_load();
        let result = result.and_then(|()| {
            let is_listed = self
                .manager
                .plugin(id)
                .is_some_and(|plugin| plugin.root() == running.root);
            if !is_listed {
                self.manager.unload(id);
                anyhow::bail!("its folder changed while it was loaded");
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                self.bridge.borrow_mut().finish_load(id);
                self.forge.borrow_mut().finish_load(id);
                // Loading writes the runtime's declarations beside the code.
                let stamp = stamp(&running.root);
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
                    entry.stamp = stamp;
                }
                self.running
                    .insert(id.to_owned(), Running { stamp, ..running });
                for provider in self.forge.borrow().providers() {
                    self.provided_by
                        .insert(provider.id().to_owned(), provider.plugin().to_owned());
                }
                self.sync_loaded();
            }
            Err(error) => {
                self.bridge.borrow_mut().fail_load(id);
                self.forge.borrow_mut().fail_load(id);
                self.settings.borrow_mut().release(id);
                self.sync_loaded();
                self.fail(id, crate::failure::message_of(&error));
            }
        }
    }

    /// What the plugin added to Proofread, in words. None while it is not
    /// loaded: only its code says.
    pub fn provides(&self, id: &str) -> Option<Vec<String>> {
        self.manager.plugin(id)?;
        let bridge = self.bridge.borrow();
        let mut words: Vec<String> = self
            .forge
            .borrow()
            .providers()
            .iter()
            .filter(|provider| provider.plugin() == id)
            .map(|provider| {
                let does = |capability| provider.supports(capability);
                let mut parts = vec!["Pull requests"];
                if does(ForgeCapability::Threads) {
                    parts.push("threads");
                }
                if does(ForgeCapability::Reply) {
                    parts.push("replies");
                }
                if does(ForgeCapability::Submit) {
                    parts.push("sent reviews");
                }
                let hosts = match provider.hosts() {
                    [] => provider.title().to_owned(),
                    hosts => and(hosts),
                };
                format!("{} for {hosts}", and(&parts))
            })
            .collect();
        let mut add = |kind: &str, titles: Vec<String>| {
            if !titles.is_empty() {
                words.push(format!("{kind}: {}", titles.join(", ")));
            }
        };
        if bridge.plugin() == Some(id) {
            let titles = bridge.contributions().iter();
            add(
                "Comparisons",
                titles.map(|it| it.title().to_owned()).collect(),
            );
        }
        if bridge.group_plugin() == Some(id) {
            let titles = bridge.group_provider().into_iter();
            add(
                "Groups of changes",
                titles.map(|it| it.title().to_owned()).collect(),
            );
        }
        add(
            "Analyzers",
            titles(&bridge.analyzers(), id, |it| (it.plugin(), it.title())),
        );
        add(
            "Handoff formats",
            titles(&bridge.handoff_formats(), id, |it| {
                (it.plugin(), it.title())
            }),
        );
        add(
            "File viewers",
            titles(bridge.viewers().viewers(), id, |it| {
                (it.plugin(), it.title())
            }),
        );
        add(
            "File filters",
            titles(&bridge.filters().filters(), id, |it| {
                (it.plugin(), it.title())
            }),
        );
        add(
            "Actions on a finding",
            titles(&bridge.actions().actions(), id, |it| {
                (it.plugin(), it.title())
            }),
        );
        Some(words)
    }

    /// The plugin that provides this forge, or did before it was stopped.
    pub fn plugin_of_provider(&self, provider: &str) -> Option<&str> {
        self.provided_by.get(provider).map(String::as_str)
    }

    /// The plugin whose comparison is used for the file on screen.
    pub fn comparing_plugin(&self) -> Option<String> {
        let bridge = self.bridge.borrow();
        bridge.selection().contribution()?;
        bridge.plugin().map(str::to_owned)
    }

    pub fn grouping_plugin(&self) -> Option<String> {
        self.bridge.borrow().group_plugin().map(str::to_owned)
    }

    /// What is on its way through the plugin and cannot be called back.
    pub fn sending_through(&self, id: &str) -> Option<Sending> {
        let providers = self.providers_of(id);
        let is_its = |address: Option<(String, String)>| {
            address.is_some_and(|(provider, _)| providers.contains(&provider))
        };
        let submission = self.forge_submission();
        if matches!(
            submission,
            Some(ForgeSubmission::Sending | ForgeSubmission::Checking { before_send: true })
        ) && is_its(self.forge_submission_address())
        {
            return Some(Sending::Review);
        }
        if !is_its(self.forge_opened_address()) {
            return None;
        }
        if matches!(self.forge_write(), Some(ForgeWrite::Sending { .. })) {
            Some(Sending::Reply)
        } else {
            (!self.pending_forge_acts().is_empty()).then_some(Sending::Act)
        }
    }
}

fn titles<T>(all: &[T], plugin: &str, of: impl Fn(&T) -> (&str, &str)) -> Vec<String> {
    all.iter()
        .map(of)
        .filter(|(by, _)| *by == plugin)
        .map(|(_, title)| title.to_owned())
        .collect()
}

fn and(parts: &[impl AsRef<str>]) -> String {
    match parts {
        [] => String::new(),
        [only] => only.as_ref().to_owned(),
        [first @ .., last] => {
            let first: Vec<&str> = first.iter().map(AsRef::as_ref).collect();
            format!("{} and {}", first.join(", "), last.as_ref())
        }
    }
}

fn carry_out(plugins: &Path, all_data: Option<&Path>, removal: &Removal) -> Vec<String> {
    let path = &removal.path;
    let folder = delete_folder(plugins, path, &removal.folder)
        .map_err(|why| format!("{}: {why}", path.display()));
    let data = all_data
        .map_or(Ok(()), |all| delete_data(all, &removal.data))
        .map_err(|why| format!("{}: {why}", removal.data.display()));
    [folder, data].into_iter().filter_map(Result::err).collect()
}

/// Why what is kept secret for a plugin is not all gone.
fn secrets_left(files: &SecretFiles, id: &str) -> Option<String> {
    let why = files.delete_all_of(id).err()?;
    let folder = files.folder(id)?;
    Some(format!("{}: {why}", folder.display()))
}

pub(super) type Failures = BTreeMap<String, super::LoadFailure>;
