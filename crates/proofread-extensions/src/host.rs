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

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Context, ParentElement as _, Styled as _, Task, Window};
use gpui_shell::plugin::{ManifestError, PluginManager, PluginManifest};
use gpui_shell::{
    HostArguments, HostError, HostModule, HostResult, HostValue, ScriptView, ShellRuntime,
};
use proofread_forge_protocol::ProviderResponse;
use proofread_forge_transport::accounts::AccountStore;
use proofread_forge_transport::exchange;
use proofread_review::{ArtifactInput, Comparison, ComparisonId, FileId, ReviewSet};

use crate::action::{self, ActionState, ActionSubject, FindingAction};
use crate::analyzer::{self, AnalysisEnd, AnalysisSubject, Analyzer};
use crate::authority::{RequestedAuthority, read_manifests};
use crate::bridge::{
    BridgeState, ComparisonBridge, ComparisonToolContribution, ComparisonToolSelection,
    HOST_MODULE, PluginComparisonError, PluginComparisonResult, REGISTER_FUNCTION,
};
use crate::catalog::PluginCatalog;
use crate::filter::{self, FileFilter, FilterState, FilterSubject};
use crate::forge::{
    BranchPullRead, DECLARE_HEADLESS_FUNCTION, FetchJob, ForgeBridge, ForgeCommits, ForgeFailure,
    ForgeProviderContribution, ForgeState, ForgeSubmission, ForgeThreads, ForgeUpdate, ForgeWrite,
    PinnedRevisions, ProviderOptions, REGISTER_PROVIDER_FUNCTION, ReplyRefusal, RevisionCheck,
    SendJob, SubmitRefusal, WaitingRead,
};
use crate::group;
use crate::group::{GroupContext, GroupingState};
use crate::handoff;
use crate::handoff::{HandoffFormat, HandoffState};
use crate::sources::ExtensionSources;
use crate::surface;

/// How long a run may wait for its analyzer before it ends as failed.
pub const ANALYSIS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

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

/// Where a plugin came from, which decides how it is trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginOrigin {
    /// A first-party plugin shipped with the application. It loads at startup
    /// without an approval prompt: the user already trusted it by installing
    /// Proofread.
    Bundled,
    /// A plugin the user installed into their own plugin directory. Nothing of
    /// it runs until the user approves it, and approving it trusts its code
    /// with broad access.
    Manual,
}

impl PluginOrigin {
    /// The short line the plugin sheet shows for this origin.
    pub fn label(self) -> &'static str {
        match self {
            PluginOrigin::Bundled => "Bundled with Proofread",
            PluginOrigin::Manual => "Installed manually",
        }
    }

    /// Whether the user must approve this plugin before it runs.
    pub fn needs_approval(self) -> bool {
        matches!(self, PluginOrigin::Manual)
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
    origin: PluginOrigin,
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

    /// Whether the plugin shipped with the application or was installed by the
    /// user.
    pub fn origin(&self) -> PluginOrigin {
        self.origin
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

/// One mounted script view; the slot shows every loaded plugin's view.
pub(crate) struct LoadedView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) view: gpui_kit::Entity<ScriptView>,
    /// A bundled plugin that has nothing of its own to show: its view stays
    /// mounted so it can answer the host, but the slot draws no band for it.
    pub(crate) headless: bool,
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
    /// Every loaded plugin's view, in plugin-id order.
    loaded: Vec<LoadedView>,
    failure: Option<LoadFailure>,
    /// The comparison request/result bridge, shared with the host module and
    /// the materialized comparison surface through a GPUI global.
    bridge: Rc<RefCell<BridgeState>>,
    /// The forge provider/review bridge, a separate family with its own
    /// contribution contract, request state, and native component.
    forge: Rc<RefCell<ForgeState>>,
    /// The preparation in flight for the current comparison. Replacing the
    /// comparison drops it, which cancels work that can no longer apply.
    preparation: Option<Task<()>>,
    /// The requests being made for a forge provider. Replacing the request
    /// drops it, so a round nobody is waiting for is not applied.
    fetch: Option<Task<()>>,
    /// The requests made for discussions and replies, by request generation.
    /// They live beside the review's own, since reading a discussion or sending
    /// a reply must not cancel the fetch of the review on screen.
    side_fetches: BTreeMap<u64, Task<()>>,
    /// The reads of files' content, by read generation: a file opened in a
    /// review whose provider said to read it later.
    file_reads: BTreeMap<u64, Task<()>>,
    /// The clocks that end an analyzer run no answer ever came for.
    analysis_timeouts: BTreeMap<u64, Task<()>>,
    /// The reply being sent. Dropping it stops waiting for the answer; it does
    /// not recall a request the forge may already have received.
    sending: Option<Task<()>>,
    /// The task sending a confirmed review.
    submitting: Option<Task<()>>,
    /// Where a confirmed review is made durable before it is sent.
    journal: Option<SubmissionJournal>,
}

/// What the application does with a review that is about to be sent, before
/// the request is made. An error means the review is not sent.
pub type SubmissionJournal =
    std::rc::Rc<dyn Fn(&crate::forge::SubmissionAttempt) -> Result<(), String>>;

/// The TypeScript declarations of the `proofread` host module: the complete
/// list of host functions a plugin may import, with their signatures.
///
/// This is the one place the module's functions are declared to plugin authors
/// (editors read it as the module's types); the contract documentation under
/// `docs/plugins/` is checked against it, so a function added here without a
/// page, or a page naming a function that is not here, fails a test.
pub const HOST_MODULE_DECLARATIONS: &str = "export function register_comparison_tool(id: string, title: string, \
     mediaType: string, sourceMediaTypes?: string[]): number;\n\
     export function register_forge_provider(id: string, title: string, \
     options?: { operations?: string[]; verdicts?: string[]; hosts?: string[]; \
     api?: string }): number;\n\
     export function declare_headless(): void;\n\
     export function register_grouping_provider(id: string, title: string): number;\n\
     export function register_handoff_format(id: string, title: string, \
     mediaType: string): number;\n\
     export function register_analyzer(id: string, title: string): number;\n\
     export function register_file_filter(id: string, title: string): number;\n\
     export function register_finding_action(id: string, title: string): number;\n";

impl ExtensionHost {
    /// Create the host and run inert discovery over its plugin directory.
    ///
    /// Nothing a manifest asks for is granted here, and no script is read
    /// beyond its manifest.
    pub fn new(sources: ExtensionSources, cx: &mut Context<Self>) -> Self {
        // The bundled directory is searched first: discovery lets the first
        // directory win a duplicate id and reports the loser, so a manual copy
        // can neither replace a bundled plugin nor borrow its trust.
        let mut directories = Vec::new();
        directories.extend(sources.bundled_dir().map(Path::to_path_buf));
        directories.push(sources.plugin_dir().to_path_buf());
        let mut manager = PluginManager::new(directories);
        if let Some(data_home) = sources.data_home() {
            manager = manager.with_data_home(data_home.to_path_buf());
        }

        // Read every manifest's own `capabilities` block before anything is
        // shown or run: the resolved grant cannot enumerate every requested
        // value, and an approval sheet must not hide authority.
        let mut authorities = read_manifests(sources.plugin_dir());
        let bundled = sources
            .bundled_dir()
            .map(read_manifests)
            .unwrap_or_default();
        let bundled_ids: Vec<String> = bundled.keys().cloned().collect();
        authorities.extend(bundled);
        let mut entries = Vec::new();
        let mut problems = Vec::new();
        for result in manager.discover() {
            match result {
                Ok(manifest) => {
                    let origin = if bundled_ids.iter().any(|id| id == manifest.id()) {
                        PluginOrigin::Bundled
                    } else {
                        PluginOrigin::Manual
                    };
                    entries.push(entry_for(
                        &manifest,
                        origin,
                        authorities.get(manifest.id()).cloned(),
                    ));
                }
                Err(error) => problems.push(problem_for(&error)),
            }
        }

        // One bridge per application: a GPUI global lets the host module and a
        // materialized comparison surface reach the same request and result
        // without either owning the other.
        let bridge = ComparisonBridge::install(cx);
        let owner = cx.entity().downgrade();
        ComparisonBridge::attach_owner(cx, owner);
        let forge = ForgeBridge::install(cx);
        forge.borrow_mut().configure(
            AccountStore::in_data_home(sources.data_home()),
            sources.forge_api_bases().clone(),
        );

        // The native components are the elements a plugin may construct; they
        // exist to receive the plugin's callbacks, one family per contract.
        let components = match surface::registry() {
            Ok(components) => components,
            Err(error) => {
                return Self::unavailable(
                    sources, manager, entries, problems, bridge, forge, error,
                );
            }
        };

        // The host module is the plugin's only way to declare a contribution:
        // a comparison tool or a forge provider, each in its own family. The
        // functions record state and do not re-enter the engine.
        let module_bridge = bridge.clone();
        let module_forge = forge.clone();
        let module_group = bridge.clone();
        let module_headless = forge.clone();
        let module_handoff = bridge.clone();
        let module_analyzer = bridge.clone();
        let module_filter = bridge.clone();
        let module_action = bridge.clone();
        let module = HostModule::new(HOST_MODULE)
            .function(REGISTER_FUNCTION, move |arguments: &HostArguments| {
                register_contribution(&module_bridge, arguments)
            })
            .function(
                REGISTER_PROVIDER_FUNCTION,
                move |arguments: &HostArguments| register_forge_provider(&module_forge, arguments),
            )
            .function(DECLARE_HEADLESS_FUNCTION, move |_: &HostArguments| {
                module_headless
                    .borrow_mut()
                    .declare_headless()
                    .map_err(HostError::new)?;
                Ok(HostValue::Null)
            })
            .function(
                group::GROUPING_HOST_FUNCTION,
                move |arguments: &HostArguments| group::register_provider(&module_group, arguments),
            )
            .function(
                handoff::HANDOFF_HOST_FUNCTION,
                move |arguments: &HostArguments| {
                    handoff::register_format(&module_handoff, arguments)
                },
            )
            .function(
                analyzer::ANALYZER_HOST_FUNCTION,
                move |arguments: &HostArguments| {
                    analyzer::register_analyzer(&module_analyzer, arguments)
                },
            )
            .function(
                filter::FILTER_HOST_FUNCTION,
                move |arguments: &HostArguments| filter::register_filter(&module_filter, arguments),
            )
            .function(
                action::ACTION_HOST_FUNCTION,
                move |arguments: &HostArguments| action::register_action(&module_action, arguments),
            )
            .declarations(HOST_MODULE_DECLARATIONS);
        let manager = match manager.with_host_module(module) {
            Ok(manager) => manager,
            Err(error) => {
                return Self::unavailable(
                    sources,
                    PluginManager::new(Vec::new()),
                    entries,
                    problems,
                    bridge,
                    forge,
                    error,
                );
            }
        };

        // One runtime per application: it owns the VM and script views find it
        // without the host threading a handle through every view.
        let (runtime, runtime_problem) = match ShellRuntime::new_with_components(cx, components) {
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
            loaded: Vec::new(),
            failure: None,
            bridge,
            forge,
            preparation: None,
            fetch: None,
            side_fetches: BTreeMap::new(),
            file_reads: BTreeMap::new(),
            analysis_timeouts: BTreeMap::new(),
            sending: None,
            submitting: None,
            journal: None,
        }
    }

    /// A host whose comparison boundary could not be built still discovers and
    /// reports plugins, and reports the boundary's own problem.
    fn unavailable(
        sources: ExtensionSources,
        manager: PluginManager,
        entries: Vec<PluginEntry>,
        problems: Vec<DiscoveryProblem>,
        bridge: Rc<RefCell<BridgeState>>,
        forge: Rc<RefCell<ForgeState>>,
        problem: impl std::fmt::Display,
    ) -> Self {
        Self {
            sources,
            runtime: None,
            runtime_problem: Some(format!("{problem:#}")),
            manager,
            entries,
            problems,
            decisions: BTreeMap::new(),
            loaded: Vec::new(),
            failure: None,
            bridge,
            forge,
            preparation: None,
            fetch: None,
            side_fetches: BTreeMap::new(),
            file_reads: BTreeMap::new(),
            analysis_timeouts: BTreeMap::new(),
            sending: None,
            submitting: None,
            journal: None,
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

    /// The first loaded plugin, by id: the convenient answer when exactly one
    /// plugin is loaded. Use [`ExtensionHost::loaded_plugins`] when several may
    /// be.
    pub fn loaded(&self) -> Option<(&str, &str)> {
        self.loaded
            .first()
            .map(|loaded| (loaded.id.as_str(), loaded.name.as_str()))
    }

    /// Every loaded plugin as `(id, name)`, in id order.
    pub fn loaded_plugins(&self) -> Vec<(&str, &str)> {
        self.loaded
            .iter()
            .map(|loaded| (loaded.id.as_str(), loaded.name.as_str()))
            .collect()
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

        // Approving a plugin that is already loaded reloads it. Every other
        // loaded plugin stays: plugins compose, and one unloads without
        // touching the rest.
        self.unload_plugin(id);

        self.decisions.insert(id.to_owned(), Decision::Approved);
        // The load session is what a contribution declared during this load is
        // bound to; module evaluation and the view's `init` run inside
        // `PluginManager::load`, before it returns.
        if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
            self.bridge.borrow_mut().name_plugin(id, &entry.name);
        }
        self.bridge.borrow_mut().begin_load(id);
        self.forge.borrow_mut().begin_load(id);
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
                self.bridge.borrow_mut().finish_load(id);
                self.forge.borrow_mut().finish_load(id);
                self.failure = None;
                self.sync_loaded();
            }
            Err(error) => {
                self.bridge.borrow_mut().fail_load(id);
                self.forge.borrow_mut().fail_load(id);
                self.decisions.remove(id);
                self.sync_loaded();
                self.failure = Some(self.failure_for(id, crate::failure::message_of(&error)));
            }
        }
        cx.notify();
    }

    /// Load every bundled plugin without asking.
    ///
    /// Bundled plugins are first-party code that shipped with the application,
    /// so the user has already made the trust decision by installing it. This
    /// is the one path that loads code without a per-plugin approval, and it
    /// reads only the bundled directory the application's packaging named. A
    /// bundled plugin that fails to load is reported like any other load
    /// failure and does not stop the rest.
    pub fn load_bundled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bundled: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| entry.origin == PluginOrigin::Bundled)
            .map(|entry| entry.id.clone())
            .collect();
        for id in bundled {
            if self.manager.plugin(&id).is_none() {
                self.approve(&id, window, cx);
            }
        }
    }

    /// Refuse one plugin without running anything.
    pub fn deny(&mut self, id: &str, cx: &mut Context<Self>) {
        self.decisions.insert(id.to_owned(), Decision::Denied);
        cx.notify();
    }

    /// Unload one plugin and free its view.
    ///
    /// Everything that plugin owned — its view, its declared contributions, the
    /// selected tool, and any request or result — is dropped with it. Every
    /// other loaded plugin keeps its contributions and keeps working. The
    /// comparison context remains, and the built-in text tool is selectable
    /// again when the unloaded plugin supplied the selected tool.
    pub fn unload(&mut self, id: &str, cx: &mut Context<Self>) {
        self.unload_plugin(id);
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// What the loaded plugin declared, in declaration order.
    pub fn comparison_tools(&self) -> Vec<ComparisonToolContribution> {
        self.bridge.borrow().contributions().to_vec()
    }

    /// Which comparison presentation the workspace is showing.
    pub fn comparison_selection(&self) -> ComparisonToolSelection {
        self.bridge.borrow().selection().clone()
    }

    /// The plugin-computed result for the current comparison, when one was
    /// accepted.
    pub fn comparison_result(&self) -> Option<PluginComparisonResult> {
        self.bridge.borrow().result().cloned()
    }

    /// The latest comparison bridge failure, when one is visible.
    pub fn comparison_error(&self) -> Option<PluginComparisonError> {
        self.bridge.borrow().error().cloned()
    }

    /// What the loaded grouping provider supplied for the active review.
    ///
    /// This is review metadata, not comparison presentation: the outline reads
    /// it, and navigating a group never recomputes a comparison by itself.
    pub fn grouping_state(&self) -> GroupingState {
        self.bridge.borrow().grouping_state()
    }

    /// Provide the review a grouping provider organizes.
    ///
    /// The review is described as bounded plain data (source identity, then
    /// each comparison's identity, snapshot pair and changed files) and copied
    /// before any plugin runs, so a provider computes from the review that was
    /// actually open and its result is validated against that same description.
    /// A review the boundary cannot describe is reported in the outline rather
    /// than truncated.
    pub fn observe_review<'a>(
        &mut self,
        source: &proofread_review_id::ReviewSource,
        comparisons: impl IntoIterator<Item = &'a Comparison>,
        cx: &mut Context<Self>,
    ) {
        match GroupContext::from_review(source, comparisons) {
            Ok(context) => {
                self.bridge.borrow_mut().begin_group_review(context);
            }
            Err(problem) => {
                self.bridge.borrow_mut().fail_group_review(problem);
            }
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Suspend the outline while no review is being shown.
    ///
    /// The provider stays registered; the previous review's groups, request,
    /// and refusal are discarded, so a group from another source cannot stay
    /// live and a late result can never answer the next review.
    pub fn suspend_review(&mut self, cx: &mut Context<Self>) {
        self.bridge.borrow_mut().suspend_group_review();
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// The handoff formats the loaded plugins declared.
    ///
    /// Any number of plugins may each provide formats; the reviewer's own
    /// commands do not depend on which plugin that is.
    pub fn handoff_formats(&self) -> Vec<HandoffFormat> {
        self.bridge.borrow().handoff_formats()
    }

    /// What the handoff formatters answered to the request last made.
    pub fn handoff_state(&self) -> HandoffState {
        self.bridge.borrow().handoff_state()
    }

    /// Ask a handoff format for a document.
    ///
    /// The request is bounded plain data built from the selected findings and
    /// the review's identity. Asking again for what was already asked changes
    /// nothing. Anything the formatter answered before for another request is
    /// dropped: it can never be shown for this one, and a late answer for the
    /// older request is refused when it arrives.
    pub fn prepare_handoff(
        &mut self,
        format: &str,
        request: proofread_review::HandoffRequest,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let changed = self.bridge.borrow_mut().ask_handoff(format, request)?;
        if changed {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
        Ok(())
    }

    /// Forget the handoff request and whatever answered it. The draft and the
    /// selection are untouched.
    pub fn release_handoff(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().forget_handoff() {
            cx.notify();
        }
    }

    /// The file filters the loaded plugins declared, in load order.
    ///
    /// Any number of plugins may each provide filters. A plugin is loaded only
    /// if it is bundled or the reviewer approved it, so an unapproved plugin
    /// offers none, and disabling a plugin removes its filters.
    pub fn file_filters(&self) -> Vec<FileFilter> {
        self.bridge.borrow().filters().filters()
    }

    /// What the asked file filter answered.
    pub fn file_filter_state(&self) -> FilterState {
        self.bridge.borrow().filters().state()
    }

    /// How many filter answers were dropped because they were for a request
    /// that was no longer the current one.
    pub fn file_filter_dropped(&self) -> usize {
        self.bridge.borrow().filters().dropped()
    }

    /// Ask the filter `key` (`plugin/id`) which of `subject`'s files it keeps.
    ///
    /// Asking again for what is already asked changes nothing; asking about
    /// other files drops what answered before, and a late answer for the older
    /// request is refused when it arrives.
    pub fn ask_file_filter(
        &mut self,
        key: &str,
        subject: FilterSubject,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let changed = self.bridge.borrow_mut().filters_mut().ask(key, subject)?;
        if changed {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
        Ok(())
    }

    /// Forget the filter request and its answer. Nothing else is touched.
    pub fn release_file_filter(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().filters_mut().forget() {
            cx.notify();
        }
    }

    /// The finding actions the loaded plugins declared, in load order.
    ///
    /// Any number of plugins may each provide actions. A plugin is loaded only if
    /// it is bundled or the reviewer approved it, so an unapproved plugin offers
    /// none, and disabling a plugin removes its actions.
    pub fn finding_actions(&self) -> Vec<FindingAction> {
        self.bridge.borrow().actions().actions()
    }

    /// What the invoked finding action answered.
    pub fn finding_action_state(&self) -> ActionState {
        self.bridge.borrow().actions().state()
    }

    /// How many action answers were dropped because they were for a request
    /// that was no longer the current one.
    pub fn finding_action_dropped(&self) -> usize {
        self.bridge.borrow().actions().dropped()
    }

    /// Invoke the action `key` (`plugin/id`) on the one finding `subject`
    /// describes. `invocation` is the caller's number for it, returned with the
    /// answer. Every invocation is a new request: an answer to an earlier one
    /// is refused when it arrives.
    pub fn invoke_finding_action(
        &mut self,
        key: &str,
        subject: ActionSubject,
        invocation: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.bridge
            .borrow_mut()
            .actions_mut()
            .invoke(key, invocation, subject)?;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(())
    }

    /// Forget the action request and its answer. Nothing else is touched.
    pub fn release_finding_action(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().actions_mut().forget() {
            cx.notify();
        }
    }

    /// The analyzers the loaded plugins declared.
    ///
    /// A plugin is loaded only if it is bundled or the reviewer approved it, so
    /// every analyzer listed is one the reviewer may run; an unapproved plugin
    /// declares nothing, and disabling a plugin removes its analyzers.
    pub fn analyzers(&self) -> Vec<Analyzer> {
        self.bridge.borrow().analyzers()
    }

    /// Whether the plugin that provides `analyzer` shipped with the application
    /// (as opposed to being installed and approved by the reviewer).
    pub fn analyzer_is_bundled(&self, analyzer: &Analyzer) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == analyzer.plugin() && entry.origin == PluginOrigin::Bundled)
    }

    /// The generations and analyzer ids of the runs still waiting for an answer.
    pub fn pending_analyses(&self) -> Vec<(u64, String)> {
        self.bridge.borrow().pending_analyses()
    }

    /// Start one run of an analyzer and return its generation.
    ///
    /// The run proceeds in the background: the analyzer is asked, with the
    /// request built from `subject`, each time its plugin view renders, and
    /// answers when it is ready. A run nothing answers ends as failed after
    /// [`ANALYSIS_TIMEOUT`]. Its end is taken with
    /// [`ExtensionHost::take_analysis_ends`].
    pub fn start_analysis(
        &mut self,
        analyzer: &str,
        subject: &AnalysisSubject,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let generation = self.bridge.borrow_mut().start_analysis(analyzer, subject)?;
        let timeout = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ANALYSIS_TIMEOUT).await;
            let _ = this.update(cx, |host, cx| {
                host.analysis_timeouts.remove(&generation);
                let message = format!("it did not answer within {} s", ANALYSIS_TIMEOUT.as_secs());
                if host
                    .bridge
                    .borrow_mut()
                    .expire_analysis(generation, &message)
                {
                    cx.notify();
                }
            });
        });
        self.analysis_timeouts.insert(generation, timeout);
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(generation)
    }

    /// Take the runs that ended since this was last asked: answered, failed, or
    /// dropped because their plugin was unloaded.
    pub fn take_analysis_ends(&mut self) -> Vec<AnalysisEnd> {
        let ends = self.bridge.borrow_mut().take_analysis_ends();
        for end in &ends {
            self.analysis_timeouts.remove(&end.generation);
        }
        ends
    }

    /// Whether a run has ended and its end has not been taken.
    pub fn has_analysis_ends(&self) -> bool {
        self.bridge.borrow().has_analysis_ends()
    }

    /// The forge providers the loaded plugin declared, in declaration order.
    pub fn forge_providers(&self) -> Vec<ForgeProviderContribution> {
        self.forge.borrow().providers().to_vec()
    }

    /// The forge source whose reviews are selected, when one is.
    pub fn forge_selected(&self) -> Option<String> {
        self.forge.borrow().selected().map(str::to_owned)
    }

    /// The reviews the selected forge source supplied, when a result is
    /// current.
    pub fn forge_reviews(&self) -> Option<ReviewSet> {
        self.forge.borrow().reviews().cloned()
    }

    /// The latest forge request failure, when one is visible.
    pub fn forge_error(&self) -> Option<String> {
        self.forge.borrow().error().map(str::to_owned)
    }

    /// The failure the current forge request ended with, when it did.
    pub fn forge_failure(&self) -> Option<ForgeFailure> {
        self.forge.borrow().failure().cloned()
    }

    /// Whether the current forge request opens one review from an address,
    /// rather than listing a source's reviews.
    pub fn forge_is_opening(&self) -> bool {
        self.forge.borrow().is_opening()
    }

    /// Whether the reviewer connected an account for the provider.
    pub fn forge_account_connected(&self, provider: &str) -> bool {
        self.forge.borrow().account_connected(provider)
    }

    /// The origin (`scheme://host[:port]`) an access token connected for the
    /// provider now would be kept for and sent to, and nowhere else: that of
    /// the API address the provider uses now. Nothing when that address is not
    /// one a token may be sent to.
    pub fn forge_account_origin(&self, provider: &str) -> Option<String> {
        self.forge.borrow().account_origin(provider)
    }

    /// Keep an access token as the provider's account.
    ///
    /// Proofread keeps the token; the provider never receives it. The host
    /// attaches it to the requests it makes for that provider.
    pub fn connect_forge_account(&mut self, provider: &str, token: &str) -> Result<(), String> {
        self.forge.borrow().connect_account(provider, token)
    }

    /// Forget the provider's account.
    pub fn disconnect_forge_account(&mut self, provider: &str) -> Result<(), String> {
        self.forge.borrow().disconnect_account(provider)
    }

    /// Open the review an address names with the provider that opens links
    /// from its host, and return that provider's id.
    ///
    /// The refusal is for the person who typed the address: it says what to
    /// fix. A provider's own answer arrives later through the forge state.
    pub fn open_forge_review(
        &mut self,
        url: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let provider = self.forge.borrow_mut().request_open(url)?;
        self.fetch = None;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(provider)
    }

    /// Open the review an address names as it stood at the revisions the
    /// reviewer already read it at, and return the provider's id.
    ///
    /// The provider is asked for those revisions and no others: a review that
    /// has moved on since is not shown in their place. It is the same read-only
    /// request as [`Self::open_forge_review`], with the revisions named.
    pub fn open_forge_review_at(
        &mut self,
        url: &str,
        base: &str,
        head: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let Some(pinned) = PinnedRevisions::new(base, head) else {
            return Err("The saved revisions are not identities a provider can read.".to_owned());
        };
        let provider = self.forge.borrow_mut().request_open_at(url, Some(pinned))?;
        self.fetch = None;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(provider)
    }

    /// The provider and address the reviewer last asked to open, when one was
    /// opened by address.
    pub fn forge_opened_address(&self) -> Option<(String, String)> {
        self.forge
            .borrow()
            .last_opened()
            .map(|(provider, url)| (provider.to_owned(), url.to_owned()))
    }

    /// Ask the provider to open the address it last opened again, such as
    /// after the reviewer connected an account.
    pub fn retry_forge_open(&mut self, cx: &mut Context<Self>) {
        if !self.forge.borrow_mut().retry_open() {
            return;
        }
        self.fetch = None;
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Make the requests a provider asked for, on a background thread.
    ///
    /// The host attaches the connected account's credential here; the answer
    /// is applied only if it still belongs to the current request.
    pub(crate) fn start_fetch(&mut self, job: FetchJob, cx: &mut Context<Self>) {
        let generation = job.generation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    exchange::perform(
                        job.accounts.as_ref(),
                        &job.provider,
                        &job.base,
                        &job.requests,
                    )
                })
                .await;
            let _ = this.update(cx, |host, cx| host.finish_fetch(generation, outcome, cx));
        });
        if self.forge.borrow().is_side_generation(generation) {
            self.side_fetches.insert(generation, task);
        } else {
            self.fetch = Some(task);
        }
    }

    /// Read the content of `file` in the opened review when its provider said
    /// to read it later, because the reviewer opened it. Returns whether a read
    /// was started: a file with nothing left to read, one already being read
    /// and one that could not be read are not asked for again.
    pub fn load_forge_file(
        &mut self,
        comparison: &ComparisonId,
        file: &FileId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(job) = self.forge.borrow_mut().begin_file_read(comparison, file) else {
            return false;
        };
        let generation = job.generation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    exchange::perform(
                        job.accounts.as_ref(),
                        &job.provider,
                        &job.base,
                        &job.requests,
                    )
                })
                .await;
            let _ = this.update(cx, |host, cx| {
                host.file_reads.remove(&generation);
                if host
                    .forge
                    .borrow_mut()
                    .finish_file_read(generation, outcome)
                {
                    host.refresh_loaded_view(cx);
                    cx.notify();
                }
            });
        });
        self.file_reads.insert(generation, task);
        true
    }

    /// Why the content of `file` could not be read, when it could not.
    pub fn forge_file_problem(&self, comparison: &ComparisonId, file: &FileId) -> Option<String> {
        self.forge
            .borrow()
            .file_problem(comparison, file)
            .map(str::to_owned)
    }

    /// How many files' content is being read now. A reader that starts reads as
    /// files come near the view keeps this bounded.
    pub fn forge_files_being_read(&self) -> usize {
        self.forge.borrow().files_being_read()
    }

    /// Every file of the opened review whose content could not be read, with
    /// why, so a reader can say it where the file is drawn.
    pub fn forge_file_problems(&self) -> Vec<(ComparisonId, FileId, String)> {
        self.forge
            .borrow()
            .file_problems()
            .map(|(comparison, file, problem)| {
                (
                    ComparisonId::new(comparison),
                    FileId::new(file),
                    problem.to_owned(),
                )
            })
            .collect()
    }

    /// Every file of the opened review whose content is being read now.
    pub fn forge_files_in_reading(&self) -> Vec<(ComparisonId, FileId)> {
        self.forge
            .borrow()
            .files_in_reading()
            .map(|(comparison, file)| (comparison.clone(), file.clone()))
            .collect()
    }

    /// The discussion of the opened review: loading, loaded, unreadable, or
    /// not something the provider reads. `None` for a review that has none.
    pub fn forge_threads(&self) -> Option<ForgeThreads> {
        self.forge.borrow().threads().cloned()
    }

    /// Read the opened review's discussion again.
    pub fn refresh_forge_threads(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_threads() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    /// The commits of the opened review: loading, loaded, cut off, unreadable,
    /// or not something the provider lists. `None` until they are first asked
    /// for with [`Self::show_forge_commits`].
    pub fn forge_commits(&self) -> Option<ForgeCommits> {
        self.forge.borrow().commits().cloned()
    }

    /// Reads the opened review's commits the first time they are wanted; a
    /// provider that does not list them is never asked.
    pub fn show_forge_commits(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().ensure_commits() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    /// Reads the opened review's commits again, abandoning a read in progress.
    pub fn refresh_forge_commits(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_commits() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    /// The read of the pull requests waiting for the reviewer in the open
    /// repository: which provider and repository it was for, and where it
    /// stands. `None` until one is requested.
    pub fn forge_waiting(&self) -> Option<WaitingRead> {
        self.forge.borrow().waiting().cloned()
    }

    /// Reads the reviews waiting for the reviewer in `repository` (a web
    /// address with no credential in it) from `provider`, through the host and
    /// with the account's credential. A read in progress is abandoned. Returns
    /// whether a read was started: a provider that did not declare `list` is
    /// never asked.
    pub fn request_forge_waiting(
        &mut self,
        provider: &str,
        repository: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let started = self
            .forge
            .borrow_mut()
            .request_waiting(provider, repository);
        if started {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
        started
    }

    /// Lets go of the waiting reviews: the repository they were read for is no
    /// longer the one on screen.
    pub fn forget_forge_waiting(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow().waiting().is_some() {
            self.forge.borrow_mut().forget_waiting();
            cx.notify();
        }
    }

    /// The look for a branch's open pull request: which provider, repository
    /// and branch it was for, and where it stands. `None` until one is
    /// requested.
    pub fn forge_branch_pull(&self) -> Option<BranchPullRead> {
        self.forge.borrow().branch_pull().cloned()
    }

    /// Looks for the open pull request whose head is `branch` of `repository`
    /// (a web address with no credential in it) with `provider`, through the
    /// host and with the account's credential. `branch` is untrusted text: the
    /// provider is told it only as a value to encode. A look in progress is
    /// abandoned. Returns whether a look was started: a provider that did not
    /// declare `pull` is never asked.
    pub fn request_forge_branch_pull(
        &mut self,
        provider: &str,
        repository: &str,
        branch: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let started = self
            .forge
            .borrow_mut()
            .request_branch_pull(provider, repository, branch);
        if started {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
        started
    }

    /// Lets go of the look for a branch's pull request.
    pub fn forget_forge_branch_pull(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow().branch_pull().is_some() {
            self.forge.borrow_mut().forget_branch_pull();
            cx.notify();
        }
    }

    /// The last look at where the opened review is now.
    pub fn forge_revision_check(&self) -> Option<RevisionCheck> {
        self.forge.borrow().revision_check().cloned()
    }

    /// Look where the opened review is now: one read-only request through the
    /// host. Nothing on screen changes.
    pub fn check_forge_revisions(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_revision_check() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    /// Where the update of the opened review stands.
    pub fn forge_update(&self) -> Option<ForgeUpdate> {
        self.forge.borrow().update_state().cloned()
    }

    /// The newer review that was read and waits to replace the one shown.
    pub fn forge_staged_reviews(&self) -> Option<ReviewSet> {
        self.forge.borrow().staged_reviews().cloned()
    }

    /// Read the opened review at `base` and `head`, to replace it once read.
    /// The review on screen is untouched until [`Self::apply_forge_update`].
    pub fn update_forge_review(
        &mut self,
        base: &str,
        head: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(pinned) = PinnedRevisions::new(base, head) else {
            return Err("The newer revisions are not identities a provider can read.".to_owned());
        };
        if !self.forge.borrow_mut().request_update(pinned) {
            return Err("This pull request cannot be read at newer revisions.".to_owned());
        }
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(())
    }

    /// Replace the opened review with the newer one that was read, in one step.
    pub fn apply_forge_update(&mut self, cx: &mut Context<Self>) -> bool {
        let applied = self.forge.borrow_mut().apply_update();
        if applied {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
        applied
    }

    /// Let go of an update that was asked for.
    pub fn cancel_forge_update(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_update();
        cx.notify();
    }

    /// A number that changes whenever the discussion or the reply being made
    /// does, so a view can tell cheaply that it must look again.
    pub fn forge_discussion_revision(&self) -> u64 {
        self.forge.borrow().discussion_revision()
    }

    /// Where the reply being prepared or sent stands.
    pub fn forge_write(&self) -> Option<ForgeWrite> {
        self.forge.borrow().write().cloned()
    }

    /// Ask the provider to prepare a reply with `text` to a thread, whose first
    /// comment is `root`.
    ///
    /// Nothing is sent: the provider only describes the request, and the
    /// reviewer sees it before [`Self::confirm_forge_write`] can send it. A
    /// reply is posted as an account, so without one this is refused.
    pub fn prepare_forge_reply(
        &mut self,
        thread: &proofread_review_discussion::ThreadId,
        root: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), ReplyRefusal> {
        self.forge.borrow_mut().prepare_reply(thread, root, text)?;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(())
    }

    /// Let go of the prepared reply without sending it.
    pub fn cancel_forge_write(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_write();
        cx.notify();
    }

    /// The reviewer confirmed the prepared reply: send it, once.
    ///
    /// This is the only way a write leaves the host. A reply that is not
    /// waiting for confirmation, or was confirmed already, sends nothing.
    pub fn confirm_forge_write(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.forge.borrow_mut().confirm_write() else {
            return;
        };
        let generation = job.generation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    exchange::perform_write(
                        job.accounts.as_ref(),
                        &job.provider,
                        &job.base,
                        &job.request,
                    )
                })
                .await;
            let _ = this.update(cx, |host, cx| {
                if host.forge.borrow_mut().finish_send(generation, outcome) {
                    host.refresh_loaded_view(cx);
                    cx.notify();
                }
            });
        });
        self.sending = Some(task);
        cx.notify();
    }

    /// Choose what makes a confirmed review durable before it is sent.
    pub fn set_submission_journal(&mut self, journal: Option<SubmissionJournal>) {
        self.journal = journal;
    }

    /// Where the review being submitted stands.
    pub fn forge_submission(&self) -> Option<ForgeSubmission> {
        self.forge.borrow().submission().cloned()
    }

    /// The provider and address the review being submitted belongs to.
    pub fn forge_submission_address(&self) -> Option<(String, String)> {
        self.forge.borrow().submission_address()
    }

    /// The verdicts the opened review's provider supports, or why it takes no
    /// review from Proofread.
    pub fn forge_submit_support(&self) -> Result<Vec<proofread_review::Verdict>, String> {
        self.forge.borrow().submit_support()
    }

    /// Ask the provider to prepare the review `submission` describes.
    ///
    /// Nothing is sent. The host first reads where the pull request is now; if
    /// it is still where the review is pinned, the provider describes the one
    /// request that would create the review, the host checks it carries exactly
    /// the selected findings, and the reviewer sees it before
    /// [`Self::confirm_forge_submission`] can send it. A review is posted as an
    /// account, so without one this is refused.
    pub fn prepare_forge_submission(
        &mut self,
        submission: proofread_review::Submission,
        cx: &mut Context<Self>,
    ) -> Result<(), SubmitRefusal> {
        self.forge.borrow_mut().prepare_submission(submission)?;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(())
    }

    /// Let go of the prepared review without sending it.
    pub fn cancel_forge_submission(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_submission();
        cx.notify();
    }

    /// The reviewer confirmed the prepared review.
    ///
    /// The host reads where the pull request is now once more, and sends the
    /// review once only if it has not moved. This is the only way a review
    /// leaves the host: a review that is not waiting for confirmation, or was
    /// confirmed already, sends nothing.
    pub fn confirm_forge_submission(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().confirm_submission() {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
    }

    /// Send the confirmed review, on a background thread, with the account's
    /// credential attached here and never given to a plugin.
    pub(crate) fn start_submission_send(&mut self, job: SendJob, cx: &mut Context<Self>) {
        let generation = job.generation;
        // The attempt is made durable first: if the application ends while the
        // forge holds the answer, the record is all that is known afterwards.
        let attempt = self.forge.borrow().sending_attempt();
        if let (Some(journal), Some(attempt)) = (self.journal.clone(), attempt)
            && let Err(why) = journal(&attempt)
        {
            let why = format!(
                "Proofread could not record this attempt on this device ({why}), so it was not \
                 sent."
            );
            if self.forge.borrow_mut().refuse_send(generation, why) {
                self.refresh_loaded_view(cx);
                cx.notify();
            }
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let outcome = match crate::blocking::on_a_thread(move || {
                exchange::perform_write(
                    job.accounts.as_ref(),
                    &job.provider,
                    &job.base,
                    &job.request,
                )
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    let why = format!(
                        "Proofread could not start a background thread to send this review \
                         ({error}), so it was not sent."
                    );
                    let _ = this.update(cx, |host, cx| {
                        if host.forge.borrow_mut().refuse_send(generation, why) {
                            host.refresh_loaded_view(cx);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |host, cx| {
                if host
                    .forge
                    .borrow_mut()
                    .finish_submit_send(generation, outcome)
                {
                    host.refresh_loaded_view(cx);
                    cx.notify();
                }
            });
        });
        self.submitting = Some(task);
        cx.notify();
    }

    fn finish_fetch(
        &mut self,
        generation: u64,
        outcome: Result<Vec<ProviderResponse>, exchange::Unreachable>,
        cx: &mut Context<Self>,
    ) {
        if !self.forge.borrow_mut().finish_fetch(generation, outcome) {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Request the selected forge source's reviews from the plugin.
    ///
    /// A provider the loaded plugin did not declare is ignored: the source
    /// selector cannot invent a contribution. The request belongs to a new
    /// generation, and only an answer that echoes it is accepted.
    pub fn request_forge_reviews(&mut self, provider: &str, cx: &mut Context<Self>) {
        if !self.forge.borrow_mut().request_reviews(provider) {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Select the built-in text tool or one declared plugin contribution.
    ///
    /// A contribution that is not declared is ignored: the selection surface
    /// cannot invent a tool. Selecting a plugin tool re-runs its computation
    /// for the current comparison; selecting text leaves the built-in
    /// comparison in place and clears any plugin result.
    pub fn select_comparison_tool(
        &mut self,
        selection: ComparisonToolSelection,
        cx: &mut Context<Self>,
    ) {
        if !self.bridge.borrow_mut().select(selection) {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Provide the comparison the workspace is reviewing.
    ///
    /// The comparison is copied to bounded plain data on a background task;
    /// only the newest comparison's preparation is applied, so a late
    /// preparation for a replaced comparison cannot become the request. When a
    /// plugin tool is selected and a plugin is loaded, the prepared request is
    /// delivered by refreshing the plugin view, which materializes the
    /// comparison surface and performs the exchange.
    ///
    /// Passing no file invalidates the previous comparison's request and
    /// result without preparing anything: the detail calls this before its own
    /// fallible presentation work, so an error or an empty comparison cannot
    /// leave a plugin result alive under a comparison it no longer describes.
    pub fn observe_comparison(
        &mut self,
        comparison: &Comparison,
        file: Option<&proofread_review::FileId>,
        cx: &mut Context<Self>,
    ) {
        let generation = self.bridge.borrow_mut().begin_comparison();
        // The previous result no longer answers this comparison: invalidate it
        // now, before any new preparation completes, so a stale result cannot
        // stay on screen while the request is prepared.
        self.refresh_loaded_view(cx);
        cx.notify();
        let Some(file) = file.cloned() else {
            // No explicit artifact yet; drop any in-flight preparation. Nothing
            // is being prepared now, so the plugin region must not say it is.
            self.preparation = None;
            return;
        };
        // From here on a host preparation really is running; that is the one
        // state a region may present as loading.
        self.bridge.borrow_mut().mark_preparing(generation);
        let comparison = comparison.clone();
        let preparation = cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    ArtifactInput::for_file(&comparison, &file)
                        .map_err(|problem| problem.summary().to_owned())
                })
                .await;
            let _ = this.update(cx, |host, cx| {
                host.apply_preparation(generation, prepared, cx);
            });
        });
        self.preparation = Some(preparation);
    }

    /// Invalidate the current comparison's plugin work without a replacement.
    ///
    /// Called when the workspace leaves a comparison, such as when it selects
    /// another review source: no request or result may outlive the comparison
    /// it described.
    pub fn clear_comparison(&mut self, cx: &mut Context<Self>) {
        self.bridge.borrow_mut().begin_comparison();
        self.preparation = None;
        self.refresh_loaded_view(cx);
        cx.notify();
    }
    /// Applies a background preparation only if its comparison is current.
    fn apply_preparation(
        &mut self,
        generation: u64,
        prepared: Result<ArtifactInput, String>,
        cx: &mut Context<Self>,
    ) {
        let applied = self
            .bridge
            .borrow_mut()
            .apply_prepared(generation, prepared);
        if !applied {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    /// Ask the loaded view to rebuild, re-running its computation when its
    /// contribution is selected.
    fn refresh_loaded_view(&mut self, cx: &mut Context<Self>) {
        let views: Vec<_> = self
            .loaded
            .iter()
            .map(|loaded| loaded.view.clone())
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.refresh(cx));
        }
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

    pub(crate) fn loaded_views(&self) -> &[LoadedView] {
        &self.loaded
    }

    fn unload_plugin(&mut self, id: &str) {
        self.manager.unload(id);
        self.decisions.remove(id);
        self.bridge.borrow_mut().unload(id);
        self.forge.borrow_mut().unload(id);
        self.sync_loaded();
    }

    fn sync_loaded(&mut self) {
        let mut loaded: Vec<LoadedView> = self
            .manager
            .loaded()
            .map(|plugin| LoadedView {
                id: plugin.id().to_owned(),
                name: plugin.manifest().name().to_owned(),
                view: plugin.view().clone(),
                // Only first-party code may hide its own band: a manually
                // installed plugin always shows its identity and Unload.
                headless: self.forge.borrow().is_headless(plugin.id())
                    && self.entries.iter().any(|entry| {
                        entry.id == plugin.id() && entry.origin == PluginOrigin::Bundled
                    }),
            })
            .collect();
        loaded.sort_by(|a, b| a.id.cmp(&b.id));
        self.loaded = loaded;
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
fn entry_for(
    manifest: &PluginManifest,
    origin: PluginOrigin,
    requests: Option<RequestedAuthority>,
) -> PluginEntry {
    PluginEntry {
        id: manifest.id().to_owned(),
        name: manifest.name().to_owned(),
        version: manifest.version().to_owned(),
        origin,
        requests,
    }
}

/// The host function a plugin calls to declare its comparison tool.
///
/// It only records state: a host function may not re-enter the script engine,
/// and the load that is already in progress notifies the host when it returns.
fn register_contribution(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let media_type = arguments.string(2)?;
    let source_media_types = optional_strings(arguments, 3)?;
    let session = bridge
        .borrow_mut()
        .register_contribution(id, title, media_type, &source_media_types)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

/// An optional trailing argument that must be an array of strings, or null.
///
/// A plugin that omits it declares no additional source media, which is what
/// every tool that only compares its own format wants. The script runtime
/// marshals a missing argument and JavaScript `undefined`/`null` alike as the
/// host's null value, so all three mean "no additional source media": the
/// signature is optional and the ABI cannot tell them apart. A real value of
/// any other shape is refused rather than silently ignored.
fn optional_strings(arguments: &HostArguments, index: usize) -> Result<Vec<String>, HostError> {
    let Some(value) = arguments.get(index) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(values) = value.as_array() else {
        return Err(HostError::new(format!(
            "argument {} must be an array of strings",
            index + 1
        )));
    };
    let mut strings = Vec::with_capacity(values.len());
    for value in values {
        let Some(text) = value.as_str() else {
            return Err(HostError::new(format!(
                "argument {} must be an array of strings",
                index + 1
            )));
        };
        strings.push(text.to_owned());
    }
    Ok(strings)
}

/// The host function a plugin calls to declare its forge provider.
fn register_forge_provider(
    forge: &Rc<RefCell<ForgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let options = match arguments.get(2) {
        None => ProviderOptions::default(),
        Some(value) if value.is_null() => ProviderOptions::default(),
        Some(value) => ProviderOptions::from_host_value(value).map_err(HostError::new)?,
    };
    let session = forge
        .borrow_mut()
        .register_provider(id, title, options)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

fn problem_for(error: &ManifestError) -> DiscoveryProblem {
    DiscoveryProblem {
        path: error.path().map(Path::to_path_buf),
        message: error.to_string(),
    }
}
