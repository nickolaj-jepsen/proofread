//! The extension host: what discovered plugins are, what the user approved,
//! and the one plugin view the application may currently mount.
//!
//! Discovery is inert. A manifest is read and nothing else happens until the
//! user approves that plugin in the plugin sheet; denial never calls into the
//! script runtime, and an approved load that fails leaves the host usable.
//!
//! Capability restrictions are host-granted in-process authority, not an
//! operating-system sandbox. A plugin runs in the Proofread process, and the
//! fixture is granted its own storage and nothing else: no network, no
//! subprocess, no raw repository filesystem and no checkout.

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Context, ParentElement as _, Styled as _, Window};
use gpui_shell::plugin::{ManifestError, PluginManager, PluginManifest};
use gpui_shell::{ScriptView, ShellRuntime};

use crate::authority::{RequestedAuthority, read_manifests};
use crate::catalog::PluginCatalog;
use crate::sources::ExtensionSources;

/// How far one discovered plugin has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginStatus {
    /// Discovered and not approved; its code has not run.
    Available,
    /// The user refused approval; its code has not run.
    Denied,
    /// Approved, loaded, and mounted in the plugin slot.
    Loaded,
    /// Approval was given but the plugin failed to load.
    Failed,
}

impl PluginStatus {
    /// The short state line the plugin sheet shows.
    pub fn label(self) -> &'static str {
        match self {
            PluginStatus::Available => "Not loaded",
            PluginStatus::Denied => "Denied — no code has run",
            PluginStatus::Loaded => "Loaded",
            PluginStatus::Failed => "Couldn't load",
        }
    }
}

/// One discovered plugin, as the approval sheet presents it before anything
/// runs.
///
/// The fields come from the inert manifest. `requests` names the capability
/// classes this host can read from the resolved grant; the grant itself is
/// exactly the plugin's own `capabilities` block.
#[derive(Clone)]
pub struct PluginEntry {
    id: String,
    name: String,
    version: String,
    /// The manifest's requested authority, or `None` when the host could not
    /// read it and must refuse approval.
    requests: Option<RequestedAuthority>,
}

impl PluginEntry {
    /// The manifest's stable plugin identity.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The manifest's human-readable name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The plugin's own version, or `unknown` when the manifest omits it.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Whether the host could read what this plugin asks for.
    ///
    /// Approval is refused when this is `false`: loading a plugin whose
    /// authority cannot be shown would grant unreviewed access.
    pub fn requests_are_known(&self) -> bool {
        self.requests.is_some()
    }

    /// What the plugin asks for, as approval-sheet lines.
    ///
    /// Every entry of the manifest's `capabilities` block is represented,
    /// including network hosts, filesystem roots, command execution,
    /// environment variables, clipboard and process exit; values this host does
    /// not model are shown as JSON rather than dropped. The plugin's own
    /// storage is listed even when the block omits it, because that grant
    /// defaults on.
    pub(crate) fn request_lines(&self) -> &[String] {
        self.requests
            .as_ref()
            .map_or(&[], RequestedAuthority::lines)
    }

    /// The requests as one line, for the accessible label.
    pub fn request_summary(&self) -> String {
        match &self.requests {
            Some(authority) => authority.summary(),
            None => "requested authority unavailable; approval is disabled".to_owned(),
        }
    }
}

/// A manifest this host found but could not read.
pub struct DiscoveryProblem {
    path: Option<std::path::PathBuf>,
    message: String,
}

impl DiscoveryProblem {
    /// The manifest file, when the problem came from one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What was wrong, with the manifest's own instruction for fixing it.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// A plugin that was approved and then failed to load.
pub struct LoadFailure {
    id: String,
    name: String,
    message: String,
}

impl LoadFailure {
    /// The plugin that failed.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The plugin's display name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The script runtime's own diagnostic.
    pub fn message(&self) -> &str {
        &self.message
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Approved,
    Denied,
}

/// The one mounted script view; the slot is bounded and single.
pub(crate) struct LoadedView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) view: gpui_kit::Entity<ScriptView>,
}

/// Proofread's extension host.
///
/// It owns the script runtime, the plugin lifecycle, the user's approval
/// decisions, and the view currently granted the bounded slot. Views observe it
/// rather than reaching into the runtime.
pub struct ExtensionHost {
    sources: ExtensionSources,
    runtime: Option<Rc<ShellRuntime>>,
    runtime_problem: Option<String>,
    manager: PluginManager,
    entries: Vec<PluginEntry>,
    problems: Vec<DiscoveryProblem>,
    decisions: BTreeMap<String, Decision>,
    loaded: Option<LoadedView>,
    failure: Option<LoadFailure>,
}

impl ExtensionHost {
    /// Create the host and run inert discovery over its plugin directory.
    ///
    /// Nothing a manifest asks for is granted here, and no script is read
    /// beyond its manifest.
    pub fn new(sources: ExtensionSources, cx: &mut Context<Self>) -> Self {
        let mut manager = PluginManager::new(vec![sources.plugin_dir().to_path_buf()])
            .with_data_home(sources.data_home().to_path_buf());

        // Read every manifest's own `capabilities` block before anything is
        // shown or run: the resolved grant cannot enumerate every requested
        // value, and an approval sheet must not hide authority.
        let authorities = read_manifests(sources.plugin_dir());
        let mut entries = Vec::new();
        let mut problems = Vec::new();
        for result in manager.discover() {
            match result {
                Ok(manifest) => entries.push(entry_for(
                    &manifest,
                    authorities.get(manifest.id()).cloned(),
                )),
                Err(error) => problems.push(problem_for(&error)),
            }
        }

        // One runtime per application: it owns the VM and script views find it
        // without the host threading a handle through every view.
        let (runtime, runtime_problem) = match ShellRuntime::new(cx) {
            Ok(runtime) => (Some(runtime), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };

        Self {
            sources,
            runtime,
            runtime_problem,
            manager,
            entries,
            problems,
            decisions: BTreeMap::new(),
            loaded: None,
            failure: None,
        }
    }

    /// The plugins discovery found, in path order.
    pub fn entries(&self) -> &[PluginEntry] {
        &self.entries
    }

    /// The manifests discovery could not read.
    pub fn problems(&self) -> &[DiscoveryProblem] {
        &self.problems
    }

    /// The directory discovery reads, shown so the list is accountable.
    pub fn plugin_dir(&self) -> &Path {
        self.sources.plugin_dir()
    }

    /// What happened to one discovered plugin so far.
    pub fn status(&self, id: &str) -> PluginStatus {
        if self.manager.plugin(id).is_some() {
            PluginStatus::Loaded
        } else if self
            .failure
            .as_ref()
            .is_some_and(|failure| failure.id == id)
        {
            PluginStatus::Failed
        } else if matches!(self.decisions.get(id), Some(Decision::Denied)) {
            PluginStatus::Denied
        } else {
            PluginStatus::Available
        }
    }

    /// The load failure the slot must report, if any.
    pub fn failure(&self) -> Option<&LoadFailure> {
        self.failure.as_ref()
    }

    /// Whether the script runtime itself could not start.
    pub fn runtime_problem(&self) -> Option<&str> {
        self.runtime_problem.as_deref()
    }

    /// The plugin currently holding the slot.
    pub fn loaded(&self) -> Option<(&str, &str)> {
        self.loaded
            .as_ref()
            .map(|loaded| (loaded.id.as_str(), loaded.name.as_str()))
    }

    /// Approve one plugin and load it into the slot.
    ///
    /// This is the only path that evaluates plugin code. `PluginManager::load`
    /// asks this host's recorded decision again before the manifest's
    /// capabilities become a policy; a denial never reaches it.
    pub fn approve(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Fail closed: without a readable description of what the manifest
        // asks for, there is nothing to approve.
        if self.request_lines_of(id).is_none() {
            self.failure = Some(
                self.failure_for(
                    id,
                    "the plugin's requested authority could not be read, so it was not loaded"
                        .to_owned(),
                ),
            );
            cx.notify();
            return;
        }

        let Some(runtime) = self.runtime.clone() else {
            self.failure = Some(
                self.failure_for(
                    id,
                    self.runtime_problem
                        .clone()
                        .unwrap_or_else(|| "the script runtime is unavailable".to_owned()),
                ),
            );
            cx.notify();
            return;
        };

        // The slot is bounded and single: approving another plugin replaces the
        // view that currently holds it.
        self.unload_all();

        self.decisions.insert(id.to_owned(), Decision::Approved);
        let decisions = &self.decisions;
        let result = self.manager.load(
            &runtime,
            id,
            |manifest| matches!(decisions.get(manifest.id()), Some(Decision::Approved)),
            window,
            cx,
        );

        match result {
            Ok(()) => {
                self.failure = None;
                self.sync_loaded();
            }
            Err(error) => {
                self.decisions.remove(id);
                self.sync_loaded();
                self.failure = Some(self.failure_for(id, format!("{error:#}")));
            }
        }
        cx.notify();
    }

    /// Refuse one plugin without running anything.
    pub fn deny(&mut self, id: &str, cx: &mut Context<Self>) {
        self.decisions.insert(id.to_owned(), Decision::Denied);
        cx.notify();
    }

    /// Remove the plugin view from the slot and free it.
    pub fn unload_loaded(&mut self, cx: &mut Context<Self>) {
        self.unload_all();
        cx.notify();
    }

    /// Clear the reported load failure and restore the empty slot.
    pub fn dismiss_failure(&mut self, cx: &mut Context<Self>) {
        self.failure = None;
        cx.notify();
    }

    /// Open the approval sheet over the current window.
    pub fn open_catalog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let host = cx.entity();
        let catalog = cx.new(move |cx| PluginCatalog::new(host, cx));
        window.open_dialog(cx, move |dialog, _window, _cx| {
            dialog.title("Plugins").child(catalog.clone()).footer(
                gpui_kit::base::h_flex().justify_end().child(
                    gpui_kit::component::button::Button::new("plugins-close")
                        .label("Close")
                        .on_click(|_: &gpui_kit::ClickEvent, window, cx| {
                            window.close_dialog(cx);
                        }),
                ),
            )
        });
    }

    pub(crate) fn loaded_view(&self) -> Option<&LoadedView> {
        self.loaded.as_ref()
    }

    fn unload_all(&mut self) {
        let ids: Vec<String> = self
            .manager
            .loaded()
            .map(|plugin| plugin.id().to_owned())
            .collect();
        for id in ids {
            self.manager.unload(&id);
            self.decisions.remove(&id);
        }
        self.sync_loaded();
    }

    fn sync_loaded(&mut self) {
        self.loaded = self.manager.loaded().next().map(|plugin| LoadedView {
            id: plugin.id().to_owned(),
            name: plugin.manifest().name().to_owned(),
            view: plugin.view().clone(),
        });
    }

    /// The requested authority of one discovered plugin, if it was readable.
    pub(crate) fn request_lines_of(&self, id: &str) -> Option<&[String]> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.requests.as_ref())
            .map(RequestedAuthority::lines)
    }

    fn failure_for(&self, id: &str, message: String) -> LoadFailure {
        let name = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| id.to_owned());
        LoadFailure {
            id: id.to_owned(),
            name,
            message,
        }
    }
}

/// Read one discovered manifest into the sheet's inert row.
fn entry_for(manifest: &PluginManifest, requests: Option<RequestedAuthority>) -> PluginEntry {
    PluginEntry {
        id: manifest.id().to_owned(),
        name: manifest.name().to_owned(),
        version: manifest.version().to_owned(),
        requests,
    }
}

fn problem_for(error: &ManifestError) -> DiscoveryProblem {
    DiscoveryProblem {
        path: error.path().map(Path::to_path_buf),
        message: error.to_string(),
    }
}
