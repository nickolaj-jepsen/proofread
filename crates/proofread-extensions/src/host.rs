use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, Context, Subscription, Task};
use gpui_shell::plugin::PluginManager;
use gpui_shell::{
    HostArguments, HostError, HostModule, HostResult, HostValue, ScriptView, ShellRuntime,
};
use proofread_forge_protocol::ProviderResponse;
use proofread_forge_transport::accounts::{AccountStore, KeptAccount, Secret};
use proofread_forge_transport::device::{self, Poll};
use proofread_forge_transport::exchange;
use proofread_preferences::{DeclaredPlugin, PluginSettings};
use proofread_review::{ArtifactInput, Comparison, ComparisonId, FileId, ReviewSet};

use crate::action::{self, ActionState, ActionSubject, FindingAction};
use crate::analyzer::{self, AnalysisEnd, AnalysisSubject, Analyzer};
use crate::authority::{Request, RequestedAuthority};
use crate::bridge::{
    BridgeState, ComparisonBridge, ComparisonToolContribution, ComparisonToolSelection,
    HOST_MODULE, PluginComparisonError, PluginComparisonResult, REGISTER_FUNCTION,
};
use crate::filter::{self, FileFilter, FilterState, FilterSubject};
use crate::forge::{
    AccountNews, BranchPullRead, DECLARE_HEADLESS_FUNCTION, FetchJob, ForgeAccount, ForgeBridge,
    ForgeCommits, ForgeFailure, ForgeProviderContribution, ForgeState, ForgeSubmission,
    ForgeThreads, ForgeUpdate, ForgeWrite, PinnedRevisions, ProviderOptions,
    REGISTER_PROVIDER_FUNCTION, ReplyRefusal, RevisionCheck, SendJob, SignInTarget, SubmitRefusal,
    WaitingRead,
};
use crate::group;
use crate::group::{GroupContext, GroupingState};
use crate::handoff;
use crate::handoff::{HandoffFormat, HandoffState, ListsCommits};
use crate::secrets::SecretState;
use crate::settings::{self, SettingValues, SettingsState};
use crate::sources::ExtensionSources;
use crate::surface;
use crate::unseen::UnseenChecks;
use crate::viewer::{self, FileViewer};

mod declared;
mod installed;
mod secrets;

use installed::{ApprovalState, Discovery, Failures, Running, discover};
pub use installed::{DiscoveryProblem, PluginApproval, PluginTerms, Removed, Sending};
use secrets::SecretFileReads;

pub const ANALYSIS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginStatus {
    NotLoaded,
    Loaded,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginOrigin {
    Bundled,
    Manual,
}

impl PluginOrigin {
    pub fn needs_approval(self) -> bool {
        matches!(self, PluginOrigin::Manual)
    }
}

/// A plugin as it is in its folder, which need not be as it runs.
#[derive(Clone)]
pub struct PluginEntry {
    id: String,
    name: String,
    version: String,
    origin: PluginOrigin,
    root: PathBuf,
    stamp: u64,
    requests: Option<RequestedAuthority>,
    settings: PluginSettings,
    has_data: bool,
    is_missing: bool,
    broken: Option<String>,
}

impl PluginEntry {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn origin(&self) -> PluginOrigin {
        self.origin
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What it asks the runtime for. None when that could not be read.
    pub fn requests(&self) -> Option<&[Request]> {
        self.requests.as_ref().map(RequestedAuthority::requests)
    }

    /// What it asks for in words, with its settings as its page names them.
    pub fn words_of(&self, request: &Request) -> String {
        request.words(&self.settings)
    }

    /// What can be set for it, as its folder says.
    pub fn settings(&self) -> &PluginSettings {
        &self.settings
    }

    pub fn terms(&self) -> Option<PluginTerms> {
        Some(PluginTerms {
            root: self.root.clone(),
            requests: self.requests()?.to_vec(),
            words: self
                .requests()?
                .iter()
                .map(|it| self.words_of(it))
                .collect(),
        })
    }

    /// Its folder is gone or holds something else, and it runs on.
    pub fn is_missing(&self) -> bool {
        self.is_missing
    }

    /// Why its folder cannot be loaded any more, while it runs on.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    fn is_whole(&self) -> bool {
        !self.is_missing && self.broken.is_none()
    }
}

pub struct LoadFailure {
    id: String,
    name: String,
    message: String,
}

impl LoadFailure {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

pub(crate) struct LoadedView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) view: gpui_kit::Entity<ScriptView>,
    pub(crate) headless: bool,
}

pub struct ExtensionHost {
    sources: ExtensionSources,
    runtime: Option<Rc<ShellRuntime>>,
    runtime_problem: Option<String>,
    manager: PluginManager,
    entries: Vec<PluginEntry>,
    problems: Vec<DiscoveryProblem>,
    approvals: ApprovalState,
    running: BTreeMap<String, Running>,
    /// What began to load since Proofread started.
    has_run: BTreeSet<String>,
    /// The plugin that last provided each forge.
    provided_by: BTreeMap<String, String>,
    loaded: Vec<LoadedView>,
    failures: Failures,
    /// The plugin whose failure is told beside the review, until dismissed.
    told: Option<String>,
    bridge: Rc<RefCell<BridgeState>>,
    forge: Rc<RefCell<ForgeState>>,
    settings: Rc<RefCell<SettingsState>>,
    values: Option<SettingSource>,
    secrets: SecretState,
    secret_reads: SecretFileReads,
    /// What `managed.json` says of the plugins.
    declared: BTreeMap<String, DeclaredPlugin>,
    /// The plugins that are the folder declared for them.
    installed_there: BTreeSet<String>,
    settings_revision: u64,
    preparation: Option<Task<()>>,
    fetch: Option<Task<()>>,
    /// The requests made for discussions and replies, by request generation.
    /// They live beside the review's own, since reading a discussion or sending
    /// a reply must not cancel the fetch of the review on screen.
    side_fetches: BTreeMap<u64, Task<()>>,
    file_reads: BTreeMap<u64, Task<()>>,
    analysis_timeouts: BTreeMap<u64, Task<()>>,
    /// While a run works: a plugin says itself when it has got on with it.
    watched_runs: Vec<Subscription>,
    /// The reply being sent. Dropping it stops waiting for the answer; it does
    /// not recall a request the forge may already have received.
    sending: Option<Task<()>>,
    acting: Option<Task<()>>,
    submitting: Option<Task<()>>,
    journal: Option<SubmissionJournal>,
    /// Dropping it stops asking the forge.
    sign_in: Option<SignInRun>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeSignIn {
    Starting,
    Waiting { code: String, page: String },
    Failed(String),
}

struct SignInRun {
    target: SignInTarget,
    state: ForgeSignIn,
    _task: Task<()>,
}

/// What the application does with a review that is about to be sent, before
/// the request is made. An error means the review is not sent.
pub type SubmissionJournal =
    std::rc::Rc<dyn Fn(&crate::forge::SubmissionAttempt) -> Result<(), String>>;

/// Tells the value of every setting of the plugins there are, by their ids.
pub type SettingSource = Rc<dyn Fn(&[PluginEntry], &mut App) -> BTreeMap<String, SettingValues>>;

pub const HOST_MODULE_DECLARATIONS: &str = "export function register_comparison_tool(id: string, title: string, \
     mediaType: string, sourceMediaTypes?: string[]): number;\n\
     export function register_forge_provider(id: string, title: string, \
     options?: { operations?: string[]; verdicts?: string[]; hosts?: string[]; \
     api?: string; token_note?: string; access_pages?: string[][] }): number;\n\
     export function declare_headless(): void;\n\
     export function register_grouping_provider(id: string, title: string): number;\n\
     /** `commits` is true when the documents list the commits of the change, or the key of the \
     switch in proofread-plugin.json that says so. Only then are they read and in the request. */\n\
     export function register_handoff_format(id: string, title: string, \
     mediaType: string, options?: { commits?: boolean | string }): number;\n\
     export function register_analyzer(id: string, title: string): number;\n\
     export function register_file_filter(id: string, title: string): number;\n\
     export function register_finding_action(id: string, title: string): number;\n\
     /** Shows changed files whose paths match `files` (`Cargo.lock`, `*.ipynb`, `docs/**`) \
     with the function `module` exports as its default: ({ path, original, modified }) => \
     { summary, parts? }. A side is { text }, { bytes } when it is not UTF-8, or null. The \
     module stands alone in the plugin's folder: it imports nothing and runs outside the \
     view. */\n\
     export function register_file_viewer(id: string, title: string, \
     options: { files: string[]; module: string }): number;\n\
     /** Returns the handle read_setting takes. Call it once, while the plugin loads, and \
     give it to nobody: whoever has it reads this plugin's settings. It ends when the plugin is \
     unloaded. */\n\
     export function claim_settings(): string;\n\
     /** The value a setting declared in proofread-plugin.json has now: what was chosen, else its \
     default, else null. A folder is a full path, and a secret its text: keep it out of \
     what you draw, save and log. Call it whenever the value is needed, as the \
     view is drawn again after a change. A key that is not declared is an error. */\n\
     export function read_setting(handle: string, \
     key: string): boolean | number | string | null;\n";

impl ExtensionHost {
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

        let found = discover(&sources, &mut manager);

        let bridge = ComparisonBridge::install(cx);
        let owner = cx.entity().downgrade();
        ComparisonBridge::attach_owner(cx, owner);
        crate::unseen::install(cx);
        let forge = ForgeBridge::install(cx);
        forge.borrow_mut().configure(
            AccountStore::in_data_home(sources.data_home()),
            sources.forge_api_bases().clone(),
        );
        forge
            .borrow_mut()
            .configure_sign_in(sources.forge_sign_in_origins().clone());

        let settings = Rc::new(RefCell::new(SettingsState::default()));

        let components = match surface::registry() {
            Ok(components) => components,
            Err(error) => {
                return Self::with_runtime(
                    sources,
                    manager,
                    found,
                    bridge,
                    forge,
                    Err(format!("{error:#}")),
                );
            }
        };

        let module_bridge = bridge.clone();
        let module_forge = forge.clone();
        let module_group = bridge.clone();
        let module_headless = forge.clone();
        let module_handoff = bridge.clone();
        let module_analyzer = bridge.clone();
        let module_filter = bridge.clone();
        let module_action = bridge.clone();
        let module_viewer = bridge.clone();
        let module_switches = settings.clone();
        let module_claim = settings.clone();
        let module_read = settings.clone();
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
                    handoff::register_format(&module_handoff, &module_switches, arguments)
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
            .function(
                viewer::VIEWER_HOST_FUNCTION,
                move |arguments: &HostArguments| viewer::register_viewer(&module_viewer, arguments),
            )
            .function(
                settings::CLAIM_SETTINGS_FUNCTION,
                move |arguments: &HostArguments| settings::claim(&module_claim, arguments),
            )
            .function(
                settings::READ_SETTING_FUNCTION,
                move |arguments: &HostArguments| settings::read(&module_read, arguments),
            )
            .declarations(HOST_MODULE_DECLARATIONS);
        let manager = match manager.with_host_module(module) {
            Ok(manager) => manager,
            Err(error) => {
                return Self::with_runtime(
                    sources,
                    PluginManager::new(Vec::new()),
                    found,
                    bridge,
                    forge,
                    Err(format!("{error:#}")),
                );
            }
        };

        let runtime =
            ShellRuntime::new_with_components(cx, components).map_err(|error| format!("{error:#}"));
        Self {
            settings,
            ..Self::with_runtime(sources, manager, found, bridge, forge, runtime)
        }
    }

    fn with_runtime(
        sources: ExtensionSources,
        manager: PluginManager,
        found: Discovery,
        bridge: Rc<RefCell<BridgeState>>,
        forge: Rc<RefCell<ForgeState>>,
        runtime: Result<Rc<ShellRuntime>, String>,
    ) -> Self {
        let (runtime, runtime_problem) = match runtime {
            Ok(runtime) => (Some(runtime), None),
            Err(problem) => (None, Some(problem)),
        };
        let mut host = Self {
            secrets: SecretState::in_data_home(sources.data_home()),
            secret_reads: SecretFileReads::default(),
            declared: BTreeMap::new(),
            installed_there: BTreeSet::new(),
            approvals: ApprovalState::read(&sources),
            sources,
            runtime,
            runtime_problem,
            manager,
            entries: found.entries,
            problems: found.problems,
            running: BTreeMap::new(),
            has_run: BTreeSet::new(),
            provided_by: BTreeMap::new(),
            loaded: Vec::new(),
            failures: Failures::new(),
            told: None,
            bridge,
            forge,
            settings: Rc::default(),
            values: None,
            settings_revision: 0,
            preparation: None,
            fetch: None,
            side_fetches: BTreeMap::new(),
            file_reads: BTreeMap::new(),
            analysis_timeouts: BTreeMap::new(),
            watched_runs: Vec::new(),
            sending: None,
            acting: None,
            submitting: None,
            journal: None,
            sign_in: None,
        };
        host.read_secrets();
        host
    }

    pub fn entries(&self) -> &[PluginEntry] {
        &self.entries
    }

    pub fn problems(&self) -> &[DiscoveryProblem] {
        &self.problems
    }

    /// Asked for before a plugin loads, so none of its code runs without them.
    pub fn set_setting_source(&mut self, source: SettingSource) {
        self.values = Some(source);
    }

    fn setting_values(&self, cx: &mut Context<Self>) -> BTreeMap<String, SettingValues> {
        let source = self.values.clone();
        source.map_or_else(BTreeMap::new, |source| source(&self.entries, cx))
    }

    /// Hands what is set now to the plugins that run, and draws those again
    /// that would read another value.
    pub fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        let mut values = self.setting_values(cx);
        let changed: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| {
                let values = values.remove(&entry.id).unwrap_or_default();
                let secrets = self.secrets_of(&entry.id);
                let mut state = self.settings.borrow_mut();
                state.follow(&entry.id, &entry.settings, values, secrets)
            })
            .map(|entry| entry.id.clone())
            .collect();
        if changed.is_empty() {
            return;
        }
        self.settings_revision += 1;
        // What it wrote before no longer says what it would write.
        let wrote = match self.handoff_state() {
            HandoffState::Unavailable | HandoffState::Idle => None,
            HandoffState::Preparing { format, .. } | HandoffState::Ready { format, .. } => {
                Some(format)
            }
            HandoffState::Failed { format, .. } => format,
        };
        let is_outdated = self.handoff_formats().iter().any(|format| {
            wrote.as_deref() == Some(format.id()) && changed.iter().any(|id| id == format.plugin())
        });
        if is_outdated {
            self.bridge.borrow_mut().forget_handoff();
        }
        for loaded in &self.loaded {
            if changed.contains(&loaded.id) {
                loaded.view.update(cx, |view, cx| view.refresh(cx));
            }
        }
        cx.notify();
    }

    /// Another number once a plugin that runs would read another value.
    pub fn settings_revision(&self) -> u64 {
        self.settings_revision
    }

    pub fn plugin_dir(&self) -> &Path {
        self.sources.plugin_dir()
    }

    /// The failure to tell beside the review.
    pub fn failure(&self) -> Option<&LoadFailure> {
        self.failures.get(self.told.as_deref()?)
    }

    pub fn failure_of(&self, id: &str) -> Option<&LoadFailure> {
        self.failures.get(id)
    }

    pub fn runtime_problem(&self) -> Option<&str> {
        self.runtime_problem.as_deref()
    }

    pub fn loaded(&self) -> Option<(&str, &str)> {
        self.loaded
            .first()
            .map(|loaded| (loaded.id.as_str(), loaded.name.as_str()))
    }

    pub fn loaded_plugins(&self) -> Vec<(&str, &str)> {
        self.loaded
            .iter()
            .map(|loaded| (loaded.id.as_str(), loaded.name.as_str()))
            .collect()
    }

    pub fn unload(&mut self, id: &str, cx: &mut Context<Self>) {
        self.unload_plugin(id);
        // It was listed only because it ran.
        if let Some(gone) = self
            .entries
            .iter()
            .position(|it| it.id == id && !it.is_whole())
        {
            let gone = self.entries.remove(gone);
            let problem = gone.broken.map(|why| DiscoveryProblem::of(&gone.root, why));
            self.problems.extend(problem);
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    pub fn comparison_tools(&self) -> Vec<ComparisonToolContribution> {
        self.bridge.borrow().contributions().to_vec()
    }

    pub fn comparison_selection(&self) -> ComparisonToolSelection {
        self.bridge.borrow().selection().clone()
    }

    pub fn comparison_result(&self) -> Option<PluginComparisonResult> {
        self.bridge.borrow().result().cloned()
    }

    pub fn comparison_error(&self) -> Option<PluginComparisonError> {
        self.bridge.borrow().error().cloned()
    }

    pub fn grouping_state(&self) -> GroupingState {
        self.bridge.borrow().grouping_state()
    }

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

    pub fn suspend_review(&mut self, cx: &mut Context<Self>) {
        self.bridge.borrow_mut().suspend_group_review();
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    pub fn handoff_formats(&self) -> Vec<HandoffFormat> {
        self.bridge.borrow().handoff_formats()
    }

    /// Whether the format would list the commits of the change now.
    pub fn lists_commits(&self, format: &HandoffFormat) -> bool {
        match format.lists_commits() {
            ListsCommits::Never => false,
            ListsCommits::Always => true,
            ListsCommits::If(key) => self.settings.borrow().is_on(format.plugin(), key),
        }
    }

    /// What a plugin that has been loaded calls itself, else its id.
    pub fn plugin_name(&self, plugin: &str) -> String {
        match self.entry(plugin) {
            Some(entry) => entry.name.clone(),
            None => self.bridge.borrow().plugin_name(plugin),
        }
    }

    pub fn handoff_state(&self) -> HandoffState {
        self.bridge.borrow().handoff_state()
    }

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

    pub fn release_handoff(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().forget_handoff() {
            cx.notify();
        }
    }

    pub fn file_filters(&self) -> Vec<FileFilter> {
        self.bridge.borrow().filters().filters()
    }

    pub fn file_filter_state(&self) -> FilterState {
        self.bridge.borrow().filters().state()
    }

    pub fn file_filter_dropped(&self) -> usize {
        self.bridge.borrow().filters().dropped()
    }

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

    pub fn release_file_filter(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().filters_mut().forget() {
            cx.notify();
        }
    }

    pub fn file_viewers(&self) -> Vec<FileViewer> {
        self.bridge.borrow().viewers().viewers().to_vec()
    }

    /// The viewer that shows this file. One a person installed goes before one
    /// that comes with Proofread.
    pub fn file_viewer(&self, path: &str) -> Option<FileViewer> {
        let bridge = self.bridge.borrow();
        let showing = || {
            let viewers = bridge.viewers().viewers().iter();
            viewers.filter(|viewer| viewer.shows(path))
        };
        showing()
            .find(|viewer| {
                self.entry(viewer.plugin())
                    .is_some_and(|entry| entry.origin != PluginOrigin::Bundled)
            })
            .or_else(|| showing().next())
            .cloned()
    }

    pub fn finding_actions(&self) -> Vec<FindingAction> {
        self.bridge.borrow().actions().actions()
    }

    pub fn finding_action_state(&self) -> ActionState {
        self.bridge.borrow().actions().state()
    }

    pub fn finding_action_dropped(&self) -> usize {
        self.bridge.borrow().actions().dropped()
    }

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

    pub fn release_finding_action(&mut self, cx: &mut Context<Self>) {
        if self.bridge.borrow_mut().actions_mut().forget() {
            cx.notify();
        }
    }

    pub fn analyzers(&self) -> Vec<Analyzer> {
        self.bridge.borrow().analyzers()
    }

    pub fn analyzer_is_bundled(&self, analyzer: &Analyzer) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == analyzer.plugin() && entry.origin == PluginOrigin::Bundled)
    }

    pub fn pending_analyses(&self) -> Vec<(u64, String)> {
        self.bridge.borrow().pending_analyses()
    }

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
        let views = self.loaded.iter().map(|loaded| loaded.view.clone());
        self.watched_runs = views
            .map(|view| cx.observe(&view, |_, _, cx| crate::unseen::ask(cx)))
            .collect();
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(generation)
    }

    pub fn take_analysis_ends(&mut self) -> Vec<AnalysisEnd> {
        let ends = self.bridge.borrow_mut().take_analysis_ends();
        for end in &ends {
            self.analysis_timeouts.remove(&end.generation);
        }
        if self.pending_analyses().is_empty() {
            self.watched_runs.clear();
        }
        ends
    }

    /// Whether the window is the active one, as it may not be drawn when not.
    pub fn set_window_active(&mut self, is_active: bool, cx: &mut Context<Self>) {
        crate::unseen::set_active(is_active, cx);
    }

    pub fn set_unseen_checks(&mut self, checks: UnseenChecks, cx: &mut Context<Self>) {
        crate::unseen::set_checks(checks, cx);
    }

    /// How often a plugin was asked outside of a frame. Only tests ask, where
    /// every window is drawn.
    #[doc(hidden)]
    pub fn unseen_answers(&self, cx: &App) -> usize {
        crate::unseen::asked(cx)
    }

    pub fn has_analysis_ends(&self) -> bool {
        self.bridge.borrow().has_analysis_ends()
    }

    pub fn forge_providers(&self) -> Vec<ForgeProviderContribution> {
        self.forge.borrow().providers().to_vec()
    }

    pub fn forge_selected(&self) -> Option<String> {
        self.forge.borrow().selected().map(str::to_owned)
    }

    pub fn forge_reviews(&self) -> Option<Arc<ReviewSet>> {
        self.forge.borrow().reviews().cloned()
    }

    pub fn forge_error(&self) -> Option<String> {
        self.forge.borrow().error().map(str::to_owned)
    }

    pub fn forge_failure(&self) -> Option<ForgeFailure> {
        self.forge.borrow().failure().cloned()
    }

    pub fn forge_is_opening(&self) -> bool {
        self.forge.borrow().is_opening()
    }

    pub fn forge_account_connected(&self, provider: &str) -> bool {
        self.forge.borrow().account_connected(provider)
    }

    pub fn forge_account_origin(&self, provider: &str) -> Option<String> {
        self.forge.borrow().account_origin(provider)
    }

    /// Keeps a token without asking the forge about it. Only tests do.
    #[doc(hidden)]
    pub fn keep_forge_account_unchecked(
        &mut self,
        provider: &str,
        token: &str,
    ) -> Result<(), String> {
        self.forge.borrow_mut().connect_account(provider, token)
    }

    pub fn forge_account(&self, provider: &str) -> ForgeAccount {
        self.forge.borrow().account(provider)
    }

    pub fn unused_forge_accounts(&self) -> Vec<KeptAccount> {
        self.forge.borrow().unused_accounts()
    }

    /// Asks the forge about a token before it is kept: one it refuses is not,
    /// and one kept before it stays as it was. An error is about the text, not
    /// the forge's answer, which [`forge_account`](Self::forge_account) tells.
    pub fn enter_forge_account(
        &mut self,
        provider: &str,
        typed: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let token = Secret::access_token(typed)?;
        self.sign_in = None;
        self.check_account(provider, Some(token), cx)
    }

    pub fn check_forge_account(
        &mut self,
        provider: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.end_sign_in_for(provider);
        self.check_account(provider, None, cx)
    }

    fn check_account(
        &mut self,
        provider: &str,
        entered: Option<Secret>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let asked = self.forge.borrow_mut().check_account(provider, entered);
        self.refresh_loaded_view(cx);
        cx.notify();
        asked
    }

    /// Ends every sign-in and check that runs. A token that was not kept yet is
    /// forgotten.
    pub fn end_forge_account_attempts(&mut self, cx: &mut Context<Self>) {
        let signing_in = self.sign_in.take().is_some();
        if self.forge.borrow_mut().end_account_check() || signing_in {
            cx.notify();
        }
    }

    /// Ends this provider's sign-in and check, and leaves another's alone.
    pub fn end_forge_account_attempts_for(&mut self, provider: &str, cx: &mut Context<Self>) {
        let signing_in = self.end_sign_in_for(provider);
        if self.forge.borrow_mut().end_account_check_for(provider) || signing_in {
            cx.notify();
        }
    }

    fn end_sign_in_for(&mut self, provider: &str) -> bool {
        let is_its = self
            .sign_in
            .as_ref()
            .is_some_and(|run| run.target.provider == provider);
        if is_its {
            self.sign_in = None;
        }
        is_its
    }

    /// What was found out since this was last asked.
    pub fn take_forge_account_news(&mut self) -> Option<AccountNews> {
        self.forge.borrow_mut().take_account_news()
    }

    /// Changes whenever the provider's account is kept, replaced or forgotten.
    pub fn forge_account_revision(&self, provider: &str) -> u64 {
        self.forge.borrow().account_revision(provider)
    }

    pub fn retry_forge_for_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        if !self.forge.borrow_mut().retry_for_account(provider) {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    pub fn forge_offers_sign_in(&self, provider: &str) -> bool {
        self.forge.borrow().sign_in(provider).is_some()
    }

    /// The approved token is checked and kept like a pasted one, and only while
    /// this sign-in is the one that runs; it never reaches the window or the
    /// provider.
    pub fn start_forge_sign_in(
        &mut self,
        provider: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let endpoints =
            self.forge.borrow().sign_in(provider).ok_or_else(|| {
                "This provider offers no sign-in. Paste an access token.".to_owned()
            })?;
        let target = self
            .forge
            .borrow()
            .sign_in_target(provider)
            .ok_or_else(|| "This provider names no address to keep an account for.".to_owned())?;
        self.forge.borrow_mut().end_account_check();
        let owner = target.clone();
        let task = cx.spawn(async move |this, cx| {
            let show = |state: ForgeSignIn, cx: &mut gpui_kit::AsyncApp| {
                let _ = this.update(cx, |host, cx| {
                    if let Some(run) = &mut host.sign_in {
                        run.state = state;
                        cx.notify();
                    }
                });
            };
            let started = cx
                .background_spawn({
                    let endpoints = endpoints.clone();
                    async move { device::request_code(&endpoints) }
                })
                .await;
            let pending = match started {
                Ok(pending) => std::sync::Arc::new(pending),
                Err(problem) => return show(ForgeSignIn::Failed(problem), cx),
            };
            show(
                ForgeSignIn::Waiting {
                    code: pending.user_code().to_owned(),
                    page: pending.page().to_owned(),
                },
                cx,
            );
            let mut interval = pending.interval();
            let mut left = pending.lifetime();
            loop {
                if left.is_zero() {
                    return show(
                        ForgeSignIn::Failed(
                            "The code expired before it was approved. Start the sign-in again."
                                .to_owned(),
                        ),
                        cx,
                    );
                }
                let wait = interval.min(left);
                cx.background_executor().timer(wait).await;
                left = left.saturating_sub(wait);
                let outcome = cx
                    .background_spawn({
                        let (endpoints, pending) = (endpoints.clone(), pending.clone());
                        async move { device::poll(&endpoints, &pending) }
                    })
                    .await;
                match outcome {
                    Poll::Waiting => {}
                    Poll::SlowDown(longer) => interval = longer,
                    Poll::Approved(token) => {
                        let _ = this.update(cx, |host, cx| {
                            let present = host.forge.borrow().sign_in_target(&owner.provider);
                            if present.as_ref() != Some(&owner) {
                                host.sign_in = None;
                                cx.notify();
                                return;
                            }
                            let checked = host.check_account(&owner.provider, Some(token), cx);
                            match (checked, &mut host.sign_in) {
                                (Err(problem), Some(run)) => {
                                    run.state = ForgeSignIn::Failed(problem);
                                }
                                _ => host.sign_in = None,
                            }
                        });
                        return;
                    }
                    Poll::Failed(problem) => return show(ForgeSignIn::Failed(problem), cx),
                }
            }
        });
        self.sign_in = Some(SignInRun {
            target,
            state: ForgeSignIn::Starting,
            _task: task,
        });
        cx.notify();
        Ok(())
    }

    pub fn forge_sign_in(&self, provider: &str) -> Option<&ForgeSignIn> {
        self.sign_in
            .as_ref()
            .filter(|run| run.target.provider == provider)
            .map(|run| &run.state)
    }

    /// Forgets the token on this computer. The forge is not told.
    pub fn disconnect_forge_account(&mut self, provider: &str) -> Result<(), String> {
        self.end_sign_in_for(provider);
        self.forge.borrow_mut().disconnect_account(provider)
    }

    /// Forgets a token that no loaded provider uses.
    pub fn forget_unused_forge_account(&mut self, provider: &str) -> Result<(), String> {
        self.forge.borrow().forget_unused_account(provider)
    }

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

    pub fn forge_opened_address(&self) -> Option<(String, String)> {
        self.forge
            .borrow()
            .last_opened()
            .map(|(provider, url)| (provider.to_owned(), url.to_owned()))
    }

    pub fn retry_forge_open(&mut self, cx: &mut Context<Self>) {
        if !self.forge.borrow_mut().retry_open() {
            return;
        }
        self.fetch = None;
        self.refresh_loaded_view(cx);
        cx.notify();
    }

    pub(crate) fn start_fetch(&mut self, job: FetchJob, cx: &mut Context<Self>) {
        let generation = job.generation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = cx.background_spawn(async move { job.perform() }).await;
            let _ = this.update(cx, |host, cx| host.finish_fetch(generation, outcome, cx));
        });
        if self.forge.borrow().is_side_generation(generation) {
            self.side_fetches.insert(generation, task);
        } else {
            self.fetch = Some(task);
        }
    }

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
            let outcome = cx.background_spawn(async move { job.perform() }).await;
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

    pub fn forge_file_problem(&self, comparison: &ComparisonId, file: &FileId) -> Option<String> {
        self.forge
            .borrow()
            .file_problem(comparison, file)
            .map(str::to_owned)
    }

    pub fn forge_files_being_read(&self) -> usize {
        self.forge.borrow().files_being_read()
    }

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

    pub fn forge_files_in_reading(&self) -> Vec<(ComparisonId, FileId)> {
        self.forge
            .borrow()
            .files_in_reading()
            .map(|(comparison, file)| (comparison.clone(), file.clone()))
            .collect()
    }

    pub fn forge_threads(&self) -> Option<ForgeThreads> {
        self.forge.borrow().threads().cloned()
    }

    pub fn refresh_forge_threads(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_threads() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    /// Reads the threads again while those that were read stay on show.
    pub fn reread_forge_threads(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().reread_threads() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    pub fn forge_commits(&self) -> Option<ForgeCommits> {
        self.forge.borrow().commits().cloned()
    }

    pub fn show_forge_commits(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().ensure_commits() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    pub fn refresh_forge_commits(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_commits() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    pub fn forge_waiting(&self) -> Option<WaitingRead> {
        self.forge.borrow().waiting().cloned()
    }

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

    /// As [`Self::request_forge_waiting`], unseen: the list that was read stands
    /// until there is another.
    pub fn poll_forge_waiting(&mut self, provider: &str, repository: &str, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().poll_waiting(provider, repository) {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
    }

    pub fn forget_forge_waiting(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow().waiting().is_some() {
            self.forge.borrow_mut().forget_waiting();
            cx.notify();
        }
    }

    pub fn forge_branch_pull(&self) -> Option<BranchPullRead> {
        self.forge.borrow().branch_pull().cloned()
    }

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

    pub fn forget_forge_branch_pull(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow().branch_pull().is_some() {
            self.forge.borrow_mut().forget_branch_pull();
            cx.notify();
        }
    }

    pub fn forge_revision_check(&self) -> Option<RevisionCheck> {
        self.forge.borrow().revision_check().cloned()
    }

    pub fn check_forge_revisions(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().request_revision_check() {
            self.refresh_loaded_view(cx);
        }
        cx.notify();
    }

    pub fn forge_update(&self) -> Option<ForgeUpdate> {
        self.forge.borrow().update_state().cloned()
    }

    pub fn forge_staged_reviews(&self) -> Option<ReviewSet> {
        self.forge.borrow().staged_reviews().cloned()
    }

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

    pub fn apply_forge_update(&mut self, cx: &mut Context<Self>) -> bool {
        let applied = self.forge.borrow_mut().apply_update();
        if applied {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
        applied
    }

    pub fn cancel_forge_update(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_update();
        cx.notify();
    }

    pub fn forge_discussion_revision(&self) -> u64 {
        self.forge.borrow().discussion_revision()
    }

    pub fn forge_write(&self) -> Option<ForgeWrite> {
        self.forge.borrow().write().cloned()
    }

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

    pub fn cancel_forge_write(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_write();
        cx.notify();
    }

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

    /// Resolve a thread or react to a comment. It is sent without being shown
    /// first, so call this only for what the reviewer asked for by name.
    pub fn begin_forge_act(
        &mut self,
        act: crate::ForgeAct,
        cx: &mut Context<Self>,
    ) -> Result<(), ReplyRefusal> {
        self.forge.borrow_mut().begin_act(act)?;
        self.refresh_loaded_view(cx);
        cx.notify();
        Ok(())
    }

    pub fn pending_forge_acts(&self) -> Vec<crate::ForgeAct> {
        self.forge.borrow().pending_acts()
    }

    pub fn forge_act_problems(&self) -> Vec<crate::ActProblem> {
        self.forge.borrow().act_problems().to_vec()
    }

    pub fn dismiss_forge_act_problem(&mut self, act: &crate::ForgeAct, cx: &mut Context<Self>) {
        self.forge.borrow_mut().dismiss_act_problem(act);
        cx.notify();
    }

    pub(crate) fn start_act_send(&mut self, job: SendJob, cx: &mut Context<Self>) {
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
                if host.forge.borrow_mut().finish_act(generation, outcome) {
                    host.refresh_loaded_view(cx);
                    cx.notify();
                }
            });
        });
        self.acting = Some(task);
    }

    pub fn set_submission_journal(&mut self, journal: Option<SubmissionJournal>) {
        self.journal = journal;
    }

    pub fn forge_submission(&self) -> Option<ForgeSubmission> {
        self.forge.borrow().submission().cloned()
    }

    pub fn forge_submission_address(&self) -> Option<(String, String)> {
        self.forge.borrow().submission_address()
    }

    pub fn forge_submit_support(&self) -> Result<Vec<proofread_review::Verdict>, String> {
        self.forge.borrow().submit_support()
    }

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

    pub fn cancel_forge_submission(&mut self, cx: &mut Context<Self>) {
        self.forge.borrow_mut().cancel_submission();
        cx.notify();
    }

    pub fn confirm_forge_submission(&mut self, cx: &mut Context<Self>) {
        if self.forge.borrow_mut().confirm_submission() {
            self.refresh_loaded_view(cx);
            cx.notify();
        }
    }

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

    pub fn request_forge_reviews(&mut self, provider: &str, cx: &mut Context<Self>) {
        if !self.forge.borrow_mut().request_reviews(provider) {
            return;
        }
        self.refresh_loaded_view(cx);
        cx.notify();
    }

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
            self.preparation = None;
            return;
        };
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

    pub fn clear_comparison(&mut self, cx: &mut Context<Self>) {
        self.bridge.borrow_mut().begin_comparison();
        self.preparation = None;
        self.refresh_loaded_view(cx);
        cx.notify();
    }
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

    fn refresh_loaded_view(&mut self, cx: &mut Context<Self>) {
        let views: Vec<_> = self
            .loaded
            .iter()
            .map(|loaded| loaded.view.clone())
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.refresh(cx));
        }
        crate::unseen::release(cx);
        crate::unseen::ask(cx);
    }

    pub fn dismiss_failure(&mut self, cx: &mut Context<Self>) {
        self.told = None;
        cx.notify();
    }

    pub(crate) fn loaded_views(&self) -> &[LoadedView] {
        &self.loaded
    }

    fn unload_plugin(&mut self, id: &str) {
        self.manager.unload(id);
        self.running.remove(id);
        self.failures.remove(id);
        self.bridge.borrow_mut().unload(id);
        self.forge.borrow_mut().unload(id);
        self.settings.borrow_mut().release(id);
        let is_left = self.sign_in.as_ref().is_some_and(|run| {
            self.forge.borrow().sign_in_target(&run.target.provider) != Some(run.target.clone())
        });
        if is_left {
            self.sign_in = None;
        }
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
                // installed plugin always shows its identity and the way to turn it off.
                headless: self.forge.borrow().is_headless(plugin.id())
                    && self.entries.iter().any(|entry| {
                        entry.id == plugin.id() && entry.origin == PluginOrigin::Bundled
                    }),
            })
            .collect();
        loaded.sort_by(|a, b| a.id.cmp(&b.id));
        self.loaded = loaded;
    }

    fn fail(&mut self, id: &str, message: String) {
        let name = self
            .entry(id)
            .map_or_else(|| id.to_owned(), |entry| entry.name.clone());
        let failure = LoadFailure {
            id: id.to_owned(),
            name,
            message,
        };
        self.failures.insert(id.to_owned(), failure);
        self.told = Some(id.to_owned());
    }
}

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

/// The script runtime marshals a missing argument and JavaScript
/// `undefined`/`null` alike as the host's null value, so all three mean "no
/// additional source media": the signature is optional and the ABI cannot
/// tell them apart.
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
