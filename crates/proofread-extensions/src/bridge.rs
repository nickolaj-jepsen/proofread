//! The host/plugin comparison bridge: the request a host sends, the result a
//! plugin computes, and who owns either of them.
//!
//! The bridge is plain data with an explicit, versioned shape. It knows the
//! review model's [`ArtifactInput`] (both versions of one artifact) but nothing
//! about GPUI views or the script runtime's values; [`crate::surface`] maps
//! those to and from the runtime.
//!
//! # Ownership
//!
//! A request belongs to one plugin load (its session token), one selected
//! contribution, and one comparison generation. A result is accepted only when
//! it echoes the current generation, so a result computed for an older
//! comparison, an unloaded plugin, or another contribution is refused instead
//! of displayed. The bridge is emptied on unload and on a new load.
//!
//! # Versioned boundary
//!
//! Both directions are bounded plain data. The request's contract version is
//! [`proofread_review::ARTIFACT_CONTRACT_VERSION`]; the result names its own
//! schema and must echo the request generation. Every accepted field is
//! validated against a fixed bound before it reaches a view, so a plugin
//! cannot return an unbounded or ill-typed value.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::{
    ActionAsk, ActionEffect, ActionFamily, ActionState, ActionSubject, FindingAction,
};
use crate::analyzer::{AnalysisEnd, AnalysisSubject, Analyzer, AnalyzerFamily, PendingAsk};
use crate::filter::{FileFilter, FilterAsk, FilterFamily, FilterState, FilterSubject};
use crate::group::{GroupContext, GroupRequest, GroupState, GroupingState};
use crate::handoff::{HandoffAsk, HandoffDocument, HandoffFamily, HandoffFormat, HandoffState};

use gpui_kit::{App, Global};
use proofread_review::ArtifactInput;

/// The `HostModule` a plugin imports to declare a comparison contribution.
pub const HOST_MODULE: &str = "proofread";

/// The function a plugin calls from its view's `init` to declare its
/// comparison tool. It returns the load-session token the plugin must pass to
/// [`COMPONENT`].
pub const REGISTER_FUNCTION: &str = "register_comparison_tool";

/// The native component a plugin constructs with its computation callback.
pub const COMPONENT: &str = "ComparisonSurface";

/// The schema string a comparison result must carry.
pub const RESULT_SCHEMA: &str = "proofread.comparison-result/1";

/// The most comparison contributions one plugin load may declare.
const MAX_CONTRIBUTIONS: usize = 4;

/// The longest contribution id this contract carries.
const MAX_CONTRIBUTION_ID: usize = 64;

/// The longest contribution title this contract carries.
const MAX_CONTRIBUTION_TITLE: usize = 64;

/// The longest media type a contribution may declare.
const MAX_MEDIA_TYPE: usize = 128;

/// The most additional source media types one contribution may accept.
///
/// A tool that parses a format it was not handed natively (for example the
/// generic opaque bytes a Git adapter supplies) names the source media it
/// accepts, so the host can route a real repository artifact to it without the
/// adapter knowing the format.
const MAX_SOURCE_MEDIA_TYPES: usize = 4;

/// The most rows a comparison result may carry.
const MAX_RESULT_ROWS: usize = 128;

/// The longest one result row may be.
const MAX_RESULT_ROW_TEXT: usize = 256;

/// The longest result summary may be.
const MAX_RESULT_SUMMARY: usize = 256;

/// The longest content digest may be.
const MAX_RESULT_DIGEST: usize = 64;

/// The shortest content digest may be; eight lowercase hex characters is a
/// 32-bit digest written out.
const MIN_RESULT_DIGEST: usize = 8;

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// One comparison contribution a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonToolContribution {
    id: String,
    title: String,
    media_type: String,
    source_media_types: Vec<String>,
}

impl ComparisonToolContribution {
    fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        media_type: impl Into<String>,
        source_media_types: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            media_type: media_type.into(),
            source_media_types: source_media_types.into_iter().collect(),
        }
    }

    /// The contribution's stable identity within its plugin.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The title the tool selector shows.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The artifact media type this tool compares.
    ///
    /// Selecting the tool on an artifact with another media type is refused
    /// with the selected file and media named; the host never substitutes an
    /// artifact that happens to match.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// Additional source media types this tool declared it accepts.
    ///
    /// The bytes are opaque to the host: a tool that declares a generic source
    /// media such as `application/octet-stream` validates the format itself and
    /// refuses content it does not recognise.
    pub fn source_media_types(&self) -> &[String] {
        &self.source_media_types
    }

    /// Whether this tool declared that it can receive `media_type`.
    pub fn accepts_media(&self, media_type: &str) -> bool {
        self.media_type == media_type
            || self
                .source_media_types
                .iter()
                .any(|accepted| accepted == media_type)
    }
}

/// Which comparison presentation the workspace is showing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ComparisonToolSelection {
    /// The built-in text comparison, available with or without a plugin.
    #[default]
    Text,
    /// A contribution declared by the loaded plugin.
    Plugin {
        /// The selected contribution's stable identity.
        contribution: String,
    },
}

impl ComparisonToolSelection {
    /// The selected contribution id, when a plugin tool is selected.
    pub fn contribution(&self) -> Option<&str> {
        match self {
            Self::Text => None,
            Self::Plugin { contribution } => Some(contribution),
        }
    }
}

/// One row of a plugin-computed comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonResultRow {
    text: String,
    changed: bool,
}

impl ComparisonResultRow {
    fn new(text: impl Into<String>, changed: bool) -> Self {
        Self {
            text: text.into(),
            changed,
        }
    }

    /// The row's plain text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the plugin marked this row as a change.
    pub fn is_changed(&self) -> bool {
        self.changed
    }
}

/// A comparison result that crossed the boundary and was validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginComparisonResult {
    plugin: String,
    contribution: String,
    request: u64,
    path: String,
    summary: String,
    original_digest: String,
    modified_digest: String,
    rows: Vec<ComparisonResultRow>,
}

impl PluginComparisonResult {
    /// The plugin whose logic computed this result.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The contribution whose computation produced this result.
    pub fn contribution(&self) -> &str {
        &self.contribution
    }

    /// The comparison generation this result answers.
    pub fn request(&self) -> u64 {
        self.request
    }

    /// The artifact path the result was computed for.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The plugin's one-line summary.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The plugin's digest of the supplied original side.
    pub fn original_digest(&self) -> &str {
        &self.original_digest
    }

    /// The plugin's digest of the supplied modified side.
    pub fn modified_digest(&self) -> &str {
        &self.modified_digest
    }

    /// The plugin's comparison rows, in its own order.
    pub fn rows(&self) -> &[ComparisonResultRow] {
        &self.rows
    }
}

/// A bridge failure worth showing: an invalid result, a refused callback, or a
/// computation the runtime could not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginComparisonError {
    message: String,
}

impl PluginComparisonError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The diagnostic the plugin region shows.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// What preparation of the selected comparison produced.
pub(crate) enum Prepared {
    /// The comparison has an artifact this boundary can carry.
    Ready(Box<ArtifactInput>),
    /// The comparison cannot be carried, with a summary naming why.
    Unsupported(String),
}

/// The request the currently selected tool answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveRequest {
    generation: u64,
    plugin: String,
    contribution: String,
    input: ArtifactInput,
}

impl ActiveRequest {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn contribution(&self) -> &str {
        &self.contribution
    }

    pub(crate) fn input(&self) -> &ArtifactInput {
        &self.input
    }
}

/// Everything the bridge owns, in one place.
#[derive(Default)]
pub(crate) struct BridgeState {
    /// The load session of the plugin that owns the comparison family.
    session: u64,
    /// The plugin that owns the comparison family: the one whose tools are
    /// offered. Other loaded plugins own other families, or none.
    plugin: Option<String>,
    /// The names plugins are shown by, for results that must say who computed
    /// them; a plugin's identity is the fallback.
    names: std::collections::BTreeMap<String, String>,
    /// The plugin whose load is in progress, with its session token. Only one
    /// load runs at a time; every contribution it declares is bound to it.
    loading: Option<(String, u64)>,
    /// The plugin that owns the grouping family, with its load session.
    group_owner: Option<(String, u64)>,
    contributions: Vec<ComparisonToolContribution>,
    selection: ComparisonToolSelection,
    generation: u64,
    /// The comparison's preparation, independent of which plugin (if any) is
    /// loaded. `None` means nothing is being prepared for this comparison — the
    /// workspace has not selected an artifact, or it has none — which is
    /// different from a preparation that is still running; `preparing` below
    /// says which. Loading or unloading a plugin does not discard this
    /// context.
    prepared: Option<Prepared>,
    /// Whether a host preparation for the current comparison is still running.
    ///
    /// Only a genuinely in-flight preparation is presented as loading. A
    /// comparison with no explicit artifact, or one whose detail failed to
    /// present, has no work pending and must not claim any.
    preparing: bool,
    request: Option<ActiveRequest>,
    result: Option<PluginComparisonResult>,
    error: Option<PluginComparisonError>,
    /// The separate grouping family: its own provider, review context,
    /// request, validated groups, and failure. It shares the load session so
    /// one unload removes both capabilities without either borrowing the
    /// other's result.
    groups: GroupState,
    /// The handoff-format family: its formats (each owned by the plugin load
    /// that declared it), the request last made, and the document or failure
    /// that answered it.
    handoff: HandoffFamily,
    /// The background-analyzer family: its analyzers (each owned by the plugin
    /// load that declared it) and the runs started on them.
    analyzers: AnalyzerFamily,
    /// The file-filter family: its filters (each owned by the plugin load that
    /// declared it), the request last made and the answer to it.
    filters: FilterFamily,
    /// The finding-action family: its actions (each owned by the plugin load
    /// that declared it), the invocation last made and the effect that answered
    /// it.
    actions: ActionFamily,
}

impl BridgeState {
    /// Starts a plugin load and returns its session token.
    ///
    /// Plugins compose: another plugin's contributions stay in place. Each load
    /// gets its own token, so a surface or result that belongs to an earlier
    /// load of any plugin can never be mistaken for this one.
    pub(crate) fn begin_load(&mut self, plugin: &str) -> u64 {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.loading = Some((plugin.to_owned(), session));
        session
    }

    /// Records the name a plugin is shown by.
    pub(crate) fn name_plugin(&mut self, plugin: &str, name: &str) {
        self.names.insert(plugin.to_owned(), name.to_owned());
    }

    /// The name a plugin is shown by, or its identity.
    pub(crate) fn plugin_name(&self, plugin: &str) -> String {
        self.names
            .get(plugin)
            .cloned()
            .unwrap_or_else(|| plugin.to_owned())
    }

    /// Finishes a successful load.
    pub(crate) fn finish_load(&mut self, plugin: &str) {
        if self
            .loading
            .as_ref()
            .is_some_and(|(loading, _)| loading == plugin)
        {
            self.loading = None;
        }
    }

    /// Abandons a failed load without keeping anything it declared.
    pub(crate) fn fail_load(&mut self, plugin: &str) {
        self.release(plugin);
        self.loading = None;
    }

    /// Removes one plugin and everything that belonged to it, leaving every
    /// other loaded plugin's contributions untouched.
    pub(crate) fn unload(&mut self, plugin: &str) {
        self.release(plugin);
    }

    /// Releases the families `plugin` owns.
    fn release(&mut self, plugin: &str) {
        if self.plugin.as_deref() == Some(plugin) {
            self.clear_comparison_owner();
        }
        if self
            .group_owner
            .as_ref()
            .is_some_and(|(owner, _)| owner == plugin)
        {
            self.groups.clear();
            self.group_owner = None;
        }
        self.handoff.unload(plugin);
        self.analyzers.unload(plugin);
        self.filters.unload(plugin);
        self.actions.unload(plugin);
    }

    fn clear_comparison_owner(&mut self) {
        self.session = 0;
        self.plugin = None;
        self.contributions.clear();
        // The built-in tool is what remains after an unload: it needs no plugin
        // and always presents text.
        self.selection = ComparisonToolSelection::Text;
        self.request = None;
        self.result = None;
        self.error = None;
        // `prepared` and `generation` are deliberately *not* reset. The
        // prepared artifact belongs to the comparison the workspace is showing,
        // not to the plugin, so a later load may still ask a new tool about the
        // same artifact. It cannot resurrect plugin data on its own: a request
        // is only rebuilt for a selected contribution of a loaded plugin
        // (`rebuild_request`), and a result is only stored for a request that is
        // current (`store_result`). A host preparation that is still running
        // when the plugin is unloaded therefore lands on an empty plugin state,
        // which `proofread`'s lifecycle UI test observes.
    }

    /// Declares one contribution for the plugin currently loading.
    ///
    /// Only state is recorded: a host function may not re-enter the engine, and
    /// the host is notified by the load that is already in progress.
    pub(crate) fn register_contribution(
        &mut self,
        id: &str,
        title: &str,
        media_type: &str,
        source_media_types: &[String],
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{REGISTER_FUNCTION} is only available while a plugin is loading"
            ));
        };
        if let Some(owner) = self.plugin.as_deref()
            && owner != plugin
        {
            return Err(format!(
                "comparison tools are already provided by `{owner}`; unload it before \
                 loading `{plugin}`"
            ));
        }
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_CONTRIBUTION_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        {
            return Err(format!(
                "a comparison tool id must be at most {MAX_CONTRIBUTION_ID} lowercase \
                 letters, digits, `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_CONTRIBUTION_TITLE {
            return Err(format!(
                "a comparison tool needs a title of at most {MAX_CONTRIBUTION_TITLE} characters"
            ));
        }
        let media_type = media_type.trim();
        ensure_media_type(media_type, "an artifact media type")?;
        if source_media_types.len() > MAX_SOURCE_MEDIA_TYPES {
            return Err(format!(
                "a comparison tool may accept at most {MAX_SOURCE_MEDIA_TYPES} additional \
                 source media types"
            ));
        }
        let mut accepted = Vec::with_capacity(source_media_types.len());
        for source in source_media_types {
            let source = source.trim();
            ensure_media_type(source, "a source media type")?;
            if source == media_type || accepted.iter().any(|held| held == source) {
                return Err(format!(
                    "a comparison tool lists the source media type {source:?} more than once"
                ));
            }
            accepted.push(source.to_owned());
        }
        if self.contributions.len() >= MAX_CONTRIBUTIONS {
            return Err(format!(
                "a plugin may declare at most {MAX_CONTRIBUTIONS} comparison tools"
            ));
        }
        if self.contributions.iter().any(|tool| tool.id == id) {
            return Err(format!("comparison tool `{id}` is already declared"));
        }
        self.plugin = Some(plugin);
        self.session = session;
        self.contributions.push(ComparisonToolContribution::new(
            id, title, media_type, accepted,
        ));
        Ok(session)
    }

    /// What the loaded plugin declared, in declaration order.
    pub(crate) fn contributions(&self) -> &[ComparisonToolContribution] {
        &self.contributions
    }

    /// Which presentation the workspace selected.
    pub(crate) fn selection(&self) -> &ComparisonToolSelection {
        &self.selection
    }

    /// Selects a presentation; a contribution that is not declared is refused.
    pub(crate) fn select(&mut self, selection: ComparisonToolSelection) -> bool {
        if let ComparisonToolSelection::Plugin { contribution } = &selection
            && !self
                .contributions
                .iter()
                .any(|tool| &tool.id == contribution)
        {
            return false;
        }
        self.selection = selection;
        self.result = None;
        self.error = None;
        self.rebuild_request();
        true
    }

    /// Starts a new comparison context and returns its generation.
    pub(crate) fn begin_comparison(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.prepared = None;
        self.preparing = false;
        self.request = None;
        self.result = None;
        self.error = None;
        self.generation
    }

    /// Records that the host has started preparing `generation`'s artifact.
    ///
    /// This is what a region may call loading. It is cleared by the preparation
    /// applying, and by the comparison being replaced.
    pub(crate) fn mark_preparing(&mut self, generation: u64) {
        if generation == self.generation {
            self.preparing = true;
        }
    }

    /// Whether a host preparation for the current comparison is running.
    pub(crate) fn preparing(&self) -> bool {
        self.preparing
    }

    /// Applies a prepared artifact only if its comparison is still current.
    ///
    /// A `None` artifact means the comparison has nothing this contract can
    /// carry; when a plugin tool is selected that is reported rather than
    /// silently drawing nothing.
    pub(crate) fn apply_prepared(
        &mut self,
        generation: u64,
        prepared: Result<ArtifactInput, String>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.preparing = false;
        self.prepared = Some(match prepared {
            Ok(input) => Prepared::Ready(Box::new(input)),
            Err(summary) => Prepared::Unsupported(summary),
        });
        self.rebuild_request();
        self.result = None;
        true
    }

    /// Builds the active request from the current artifact, if a plugin tool
    /// is selected and a plugin is loaded.
    fn rebuild_request(&mut self) {
        // A request is built (or refused) afresh: a failure from an earlier
        // comparison or selection never survives into a current valid one, and
        // preparation that has not finished is loading, not unsupported.
        self.request = None;
        self.error = None;
        let Some(contribution) = self.selection.contribution().map(str::to_owned) else {
            return;
        };
        let Some(plugin) = self.plugin.clone() else {
            return;
        };
        let Some(prepared) = self.prepared.as_ref() else {
            return;
        };
        let input = match prepared {
            Prepared::Ready(input) => (**input).clone(),
            Prepared::Unsupported(summary) => {
                self.error = Some(PluginComparisonError::new(summary.clone()));
                return;
            }
        };
        let selected_media = input.original().media_type();
        let modified_media = input.modified().media_type();
        let Some(tool) = self
            .contributions
            .iter()
            .find(|tool| tool.id == contribution)
            .cloned()
        else {
            return;
        };
        if !tool.accepts_media(selected_media) || !tool.accepts_media(modified_media) {
            let mut accepted = tool.media_type.clone();
            for source in &tool.source_media_types {
                accepted.push_str("` or `");
                accepted.push_str(source);
            }
            let media = if tool.accepts_media(selected_media) {
                modified_media
            } else {
                selected_media
            };
            self.error = Some(PluginComparisonError::new(format!(
                "{}: the selected artifact is `{}`, but this comparison tool compares `{}`.",
                input.path(),
                media,
                accepted
            )));
            return;
        }
        self.request = Some(ActiveRequest {
            generation: self.generation,
            plugin,
            contribution,
            input,
        });
    }

    /// The current request, for the plugin surface to answer.
    pub(crate) fn request(&self) -> Option<&ActiveRequest> {
        self.request.as_ref()
    }

    /// The session token of the currently loaded plugin.
    pub(crate) fn session(&self) -> u64 {
        self.session
    }

    /// The loaded plugin's id.
    pub(crate) fn plugin(&self) -> Option<&str> {
        self.plugin.as_deref()
    }

    /// The validated result, when it answers the current request.
    pub(crate) fn result(&self) -> Option<&PluginComparisonResult> {
        self.result.as_ref()
    }

    /// The latest bridge failure, if any.
    pub(crate) fn error(&self) -> Option<&PluginComparisonError> {
        self.error.as_ref()
    }

    /// Stores a validated result if it still answers the current request.
    ///
    /// `token` is the load session of the surface that computed it: a result
    /// from an unloaded or replaced load is dropped even when a newer load
    /// declared the same contribution for the same comparison.
    pub(crate) fn store_result(&mut self, token: u64, result: PluginComparisonResult) -> bool {
        let Some(request) = self.request.as_ref() else {
            return false;
        };
        if token != self.session
            || result.request != request.generation
            || result.contribution != request.contribution
            || result.plugin != request.plugin
        {
            return false;
        }
        self.result = Some(result);
        self.error = None;
        true
    }

    /// Records a failure that is visible in the plugin region.
    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.result = None;
        self.error = Some(PluginComparisonError::new(message));
    }

    /// Declares the grouping provider for the plugin currently loading.
    ///
    /// A grouping provider belongs to the same load session as a comparison
    /// tool, so one unload removes both and a late group result can never
    /// answer a later load.
    pub(crate) fn register_group_provider(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::group::GROUPING_HOST_FUNCTION
            ));
        };
        if let Some((owner, _)) = self.group_owner.as_ref()
            && *owner != plugin
        {
            return Err(format!(
                "review groups are already provided by `{owner}`; unload it before \
                 loading `{plugin}`"
            ));
        }
        let session = self.groups.register_provider(id, title, session)?;
        self.group_owner = Some((plugin, session));
        Ok(session)
    }

    /// Declares a handoff format for the plugin currently loading.
    ///
    /// Unlike comparison tools and grouping, any number of plugins may provide
    /// formats; only a duplicate format id is refused.
    pub(crate) fn register_handoff_format(
        &mut self,
        id: &str,
        title: &str,
        media_type: &str,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::handoff::HANDOFF_HOST_FUNCTION
            ));
        };
        self.handoff
            .register(&plugin, session, id, title, media_type)
    }

    /// The handoff formats the loaded plugins declared.
    pub(crate) fn handoff_formats(&self) -> Vec<HandoffFormat> {
        self.handoff.formats()
    }

    /// One declared handoff format.
    pub(crate) fn handoff_format(&self, id: &str) -> Option<&HandoffFormat> {
        self.handoff.format(id)
    }

    /// The load session that owns a handoff format, or zero.
    pub(crate) fn handoff_session(&self, id: &str) -> u64 {
        self.handoff.session_of(id)
    }

    /// The request the formatters are asked to answer, if any.
    pub(crate) fn handoff_ask(&self) -> Option<&HandoffAsk> {
        self.handoff.current()
    }

    /// Whether the current handoff request has its answer or its failure.
    pub(crate) fn handoff_settled(&self) -> bool {
        self.handoff.is_settled()
    }

    /// Asks a format for a document; true when the request changed.
    pub(crate) fn ask_handoff(
        &mut self,
        format: &str,
        request: proofread_review::HandoffRequest,
    ) -> Result<bool, String> {
        self.handoff.ask(format, request)
    }

    /// Forgets the handoff request and whatever answered it.
    pub(crate) fn forget_handoff(&mut self) -> bool {
        self.handoff.forget()
    }

    /// Stores a validated document for the current request.
    pub(crate) fn store_handoff(
        &mut self,
        token: u64,
        generation: u64,
        document: HandoffDocument,
    ) -> bool {
        self.handoff.store(token, generation, document)
    }

    /// Records why the current handoff request has no document.
    pub(crate) fn fail_handoff(&mut self, token: u64, generation: u64, message: String) -> bool {
        self.handoff.fail(token, generation, message)
    }

    /// What the handoff family holds for the request last made.
    pub(crate) fn handoff_state(&self) -> HandoffState {
        self.handoff.state()
    }

    /// Declares a finding action for the plugin currently loading.
    ///
    /// Any number of plugins may provide actions; an action is keyed by its
    /// plugin and its id.
    pub(crate) fn register_finding_action(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::action::ACTION_HOST_FUNCTION
            ));
        };
        self.actions.register(&plugin, session, id, title)
    }

    /// The finding actions the loaded plugins declared.
    pub(crate) fn finding_actions(&self) -> Vec<FindingAction> {
        self.actions.actions()
    }

    /// The action a surface built with `id` and `token` answers for.
    pub(crate) fn finding_action_for_surface(
        &self,
        id: &str,
        token: u64,
    ) -> Option<&FindingAction> {
        self.actions.for_surface(id, token)
    }

    /// The request currently asked of an action.
    pub(crate) fn finding_action_ask(&self) -> Option<&ActionAsk> {
        self.actions.current()
    }

    /// Whether the current action request has its answer or its failure.
    pub(crate) fn finding_action_settled(&self) -> bool {
        self.actions.is_settled()
    }

    /// Invokes an action on one finding.
    pub(crate) fn invoke_finding_action(
        &mut self,
        key: &str,
        invocation: u64,
        subject: ActionSubject,
    ) -> Result<(), String> {
        self.actions.invoke(key, invocation, subject)
    }

    /// Forgets the action request and whatever answered it.
    pub(crate) fn forget_finding_action(&mut self) -> bool {
        self.actions.forget()
    }

    /// Stores a validated effect; false when it is not for the current request
    /// of the load that owns the action.
    pub(crate) fn store_finding_action(
        &mut self,
        token: u64,
        generation: u64,
        effect: ActionEffect,
    ) -> bool {
        self.actions.store(token, generation, effect)
    }

    /// Records why the current action request has no effect.
    pub(crate) fn fail_finding_action(
        &mut self,
        token: u64,
        generation: u64,
        message: String,
    ) -> bool {
        self.actions.fail(token, generation, message)
    }

    /// Counts an answer dropped for being about an older request.
    pub(crate) fn note_finding_action_dropped(&mut self) {
        self.actions.note_dropped();
    }

    /// How many action answers were dropped as stale.
    pub(crate) fn finding_action_dropped(&self) -> usize {
        self.actions.dropped()
    }

    /// What the action family holds for the invocation last made.
    pub(crate) fn finding_action_state(&self) -> ActionState {
        self.actions.state()
    }

    /// Declares a file filter for the plugin currently loading.
    ///
    /// Any number of plugins may provide filters; a filter is keyed by its
    /// plugin and its id.
    pub(crate) fn register_file_filter(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::filter::FILTER_HOST_FUNCTION
            ));
        };
        self.filters.register(&plugin, session, id, title)
    }

    /// The file filters the loaded plugins declared.
    pub(crate) fn file_filters(&self) -> Vec<FileFilter> {
        self.filters.filters()
    }

    /// The filter a surface built with `id` and `token` answers for.
    pub(crate) fn file_filter_for_surface(&self, id: &str, token: u64) -> Option<&FileFilter> {
        self.filters.for_surface(id, token)
    }

    /// The request currently asked of a filter.
    pub(crate) fn file_filter_ask(&self) -> Option<&FilterAsk> {
        self.filters.current()
    }

    /// Whether the current filter request has its answer or its failure.
    pub(crate) fn file_filter_settled(&self) -> bool {
        self.filters.is_settled()
    }

    /// Asks a filter about a comparison's files.
    pub(crate) fn ask_file_filter(
        &mut self,
        key: &str,
        subject: FilterSubject,
    ) -> Result<bool, String> {
        self.filters.ask(key, subject)
    }

    /// Forgets the filter request and whatever answered it.
    pub(crate) fn forget_file_filter(&mut self) -> bool {
        self.filters.forget()
    }

    /// Stores a validated filter answer; false when it is not for the current
    /// request of the load that owns the filter.
    pub(crate) fn store_file_filter(
        &mut self,
        token: u64,
        generation: u64,
        keep: Vec<String>,
    ) -> bool {
        self.filters.store(token, generation, keep)
    }

    /// Records why the current filter request has no answer.
    pub(crate) fn fail_file_filter(
        &mut self,
        token: u64,
        generation: u64,
        message: String,
    ) -> bool {
        self.filters.fail(token, generation, message)
    }

    /// Counts an answer that was dropped for being about an older request.
    pub(crate) fn note_file_filter_dropped(&mut self) {
        self.filters.note_dropped();
    }

    /// How many filter answers were dropped as stale.
    pub(crate) fn file_filter_dropped(&self) -> usize {
        self.filters.dropped()
    }

    /// What the filter family holds for the request last made.
    pub(crate) fn file_filter_state(&self) -> FilterState {
        self.filters.state()
    }

    /// Declares an analyzer for the plugin currently loading.
    pub(crate) fn register_analyzer(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::analyzer::ANALYZER_HOST_FUNCTION
            ));
        };
        self.analyzers.register(&plugin, session, id, title)
    }

    /// The analyzers the loaded plugins declared.
    pub(crate) fn analyzers(&self) -> Vec<Analyzer> {
        self.analyzers.analyzers()
    }

    /// One declared analyzer.
    pub(crate) fn analyzer(&self, id: &str) -> Option<&Analyzer> {
        self.analyzers.analyzer(id)
    }

    /// The load session that owns an analyzer, or zero.
    pub(crate) fn analyzer_session(&self, id: &str) -> u64 {
        self.analyzers.session_of(id)
    }

    /// Starts a run; returns its generation.
    pub(crate) fn start_analysis(
        &mut self,
        analyzer: &str,
        subject: &AnalysisSubject,
    ) -> Result<u64, String> {
        self.analyzers.start(analyzer, subject)
    }

    /// The run of `analyzer` awaiting an answer, for the load `token`.
    pub(crate) fn pending_analysis(&self, analyzer: &str, token: u64) -> Option<PendingAsk> {
        self.analyzers.pending_for(analyzer, token)
    }

    /// The generations and analyzers of the runs awaiting an answer.
    pub(crate) fn pending_analyses(&self) -> Vec<(u64, String)> {
        self.analyzers.pending()
    }

    /// Takes an analyzer's answer; true when the run ended.
    pub(crate) fn answer_analysis(
        &mut self,
        token: u64,
        generation: u64,
        answer: Result<gpui_shell::ComponentDataValue, String>,
    ) -> bool {
        self.analyzers.answer(token, generation, answer)
    }

    /// Ends a run that was not answered in time.
    pub(crate) fn expire_analysis(&mut self, generation: u64, message: &str) -> bool {
        self.analyzers.expire(generation, message)
    }

    /// Takes the runs that ended since this was last asked.
    pub(crate) fn take_analysis_ends(&mut self) -> Vec<AnalysisEnd> {
        self.analyzers.take_ends()
    }

    /// Whether a run ended and awaits the application.
    pub(crate) fn has_analysis_ends(&self) -> bool {
        self.analyzers.has_ends()
    }

    /// The load session of the plugin that owns the grouping family.
    pub(crate) fn group_session(&self) -> u64 {
        self.group_owner.as_ref().map_or(0, |(_, session)| *session)
    }

    /// Whether a plugin owns the grouping family.
    pub(crate) fn group_plugin(&self) -> Option<&str> {
        self.group_owner.as_ref().map(|(plugin, _)| plugin.as_str())
    }

    /// Starts a new review context for the grouping provider and returns its
    /// generation. The context is kept even before a plugin is loaded, so a
    /// provider approved later computes from the review already open.
    pub(crate) fn begin_group_review(&mut self, context: GroupContext) -> u64 {
        self.groups.begin_review(context)
    }

    /// The grouping provider the loaded plugin declared, if any.
    pub(crate) fn group_provider(&self) -> Option<&crate::group::GroupingProviderContribution> {
        self.groups.provider()
    }

    /// Suspends grouping while a source is being selected or loaded.
    pub(crate) fn suspend_group_review(&mut self) {
        self.groups.suspend_review();
    }

    /// Records a review the grouping boundary could not describe.
    pub(crate) fn fail_group_review(&mut self, message: String) {
        self.groups.fail_review(message);
    }

    /// The grouping request the plugin's surface must answer, if any.
    pub(crate) fn group_request(&self) -> Option<&GroupRequest> {
        self.groups.request()
    }

    /// The groups stored for a request, when that request is still current.
    pub(crate) fn groups_for(
        &self,
        request: &GroupRequest,
    ) -> Option<&proofread_review::ReviewGroups> {
        self.groups.groups_for(request)
    }

    /// Stores validated groups only if they still answer the current request.
    pub(crate) fn store_groups(
        &mut self,
        token: u64,
        generation: u64,
        groups: proofread_review::ReviewGroups,
    ) -> bool {
        if token != self.group_session() {
            return false;
        }
        self.groups.store_groups(generation, groups)
    }

    /// Records a grouping refusal worth showing.
    pub(crate) fn fail_groups(&mut self, message: impl Into<String>) {
        self.groups.fail(message);
    }

    /// What the review outline should show for the current plugin and review.
    pub(crate) fn grouping_state(&self) -> GroupingState {
        self.groups.state(self.group_owner.is_some())
    }
}

/// Checks one declared media type: a bounded token, never empty.
fn ensure_media_type(media_type: &str, what: &str) -> Result<(), String> {
    if !media_type.is_empty()
        && media_type.len() <= MAX_MEDIA_TYPE
        && media_type
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+' | '/' | '_'))
    {
        return Ok(());
    }
    Err(format!(
        "a comparison tool needs {what} of at most {MAX_MEDIA_TYPE} token characters; \
         got {media_type:?}"
    ))
}

/// Validates one plugin result against the request it answers.
///
/// The value is the runtime's plain-data result. Unknown fields, a different
/// schema, a mismatched generation, or any value over its bound is refused
/// with a message the plugin region shows.
pub(crate) fn validate_result(
    value: &gpui_shell::ComponentDataValue,
    request: &ActiveRequest,
) -> Result<PluginComparisonResult, String> {
    use gpui_shell::ComponentDataValue;

    let ComponentDataValue::Object(fields) = value else {
        return Err(format!(
            "the comparison result must be an object, got {}",
            describe_data(value)
        ));
    };
    let allowed = BTreeSet::from([
        "schema",
        "request",
        "summary",
        "original_digest",
        "modified_digest",
        "rows",
    ]);
    for (name, _) in fields {
        if !allowed.contains(name.as_str()) {
            return Err(format!("the comparison result has unknown field `{name}`"));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| format!("the comparison result is missing `{name}`"))
    };

    let schema = match field("schema")? {
        ComponentDataValue::String(schema) => schema,
        other => {
            return Err(format!(
                "`schema` must be a string, got {}",
                describe_data(other)
            ));
        }
    };
    if schema != RESULT_SCHEMA {
        return Err(format!(
            "the comparison result schema is `{schema}`, expected `{RESULT_SCHEMA}`"
        ));
    }

    let request_id = match field("request")? {
        ComponentDataValue::Number(value)
            if value.is_finite() && value.fract() == 0. && *value >= 1. =>
        {
            *value as u64
        }
        other => {
            return Err(format!(
                "`request` must be a whole comparison generation, got {}",
                describe_data(other)
            ));
        }
    };
    if request_id != request.generation {
        return Err(format!(
            "the comparison result answers generation {request_id}, \
             but generation {} is current",
            request.generation
        ));
    }

    let summary = bounded_string(field("summary")?, "summary", MAX_RESULT_SUMMARY)?;
    if summary.is_empty() {
        return Err("`summary` must not be empty".to_owned());
    }
    let original_digest = digest(field("original_digest")?, "original_digest")?;
    let modified_digest = digest(field("modified_digest")?, "modified_digest")?;

    let rows = match field("rows")? {
        ComponentDataValue::Array(rows) => rows,
        other => {
            return Err(format!(
                "`rows` must be an array, got {}",
                describe_data(other)
            ));
        }
    };
    if rows.len() > MAX_RESULT_ROWS {
        return Err(format!(
            "`rows` carries {} rows; at most {MAX_RESULT_ROWS} are accepted",
            rows.len()
        ));
    }
    let mut validated = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let ComponentDataValue::Object(fields) = row else {
            return Err(format!(
                "row {index} must be an object, got {}",
                describe_data(row)
            ));
        };
        if fields.len() != 2 {
            return Err(format!(
                "row {index} must carry exactly `text` and `changed`"
            ));
        }
        let mut text = None;
        let mut changed = None;
        for (name, value) in fields {
            match name.as_str() {
                "text" => {
                    text = Some(bounded_string(
                        value,
                        &format!("row {index} text"),
                        MAX_RESULT_ROW_TEXT,
                    )?)
                }
                "changed" => match value {
                    ComponentDataValue::Boolean(flag) => changed = Some(*flag),
                    other => {
                        return Err(format!(
                            "row {index} `changed` must be a boolean, got {}",
                            describe_data(other)
                        ));
                    }
                },
                other => return Err(format!("row {index} has unknown field `{other}`")),
            }
        }
        validated.push(ComparisonResultRow::new(
            text.ok_or_else(|| format!("row {index} is missing `text`"))?,
            changed.ok_or_else(|| format!("row {index} is missing `changed`"))?,
        ));
    }

    Ok(PluginComparisonResult {
        plugin: request.plugin.clone(),
        contribution: request.contribution.clone(),
        request: request_id,
        path: request.input.path().to_owned(),
        summary,
        original_digest,
        modified_digest,
        rows: validated,
    })
}

fn bounded_string(
    value: &gpui_shell::ComponentDataValue,
    name: &str,
    max: usize,
) -> Result<String, String> {
    let gpui_shell::ComponentDataValue::String(text) = value else {
        return Err(format!(
            "`{name}` must be a string, got {}",
            describe_data(value)
        ));
    };
    if text.chars().count() > max {
        return Err(format!(
            "`{name}` carries {} characters; at most {max} are accepted",
            text.chars().count()
        ));
    }
    Ok(text.clone())
}

fn digest(value: &gpui_shell::ComponentDataValue, name: &str) -> Result<String, String> {
    let digest = bounded_string(value, name, MAX_RESULT_DIGEST)?;
    if digest.len() < MIN_RESULT_DIGEST
        || !digest
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
    {
        return Err(format!(
            "`{name}` must be {MIN_RESULT_DIGEST}..={MAX_RESULT_DIGEST} lowercase hex characters"
        ));
    }
    Ok(digest)
}

fn describe_data(value: &gpui_shell::ComponentDataValue) -> &'static str {
    use gpui_shell::ComponentDataValue;
    match value {
        ComponentDataValue::Null => "null",
        ComponentDataValue::Boolean(_) => "a boolean",
        ComponentDataValue::Number(_) => "a number",
        ComponentDataValue::String(_) => "a string",
        ComponentDataValue::Array(_) => "an array",
        ComponentDataValue::Object(_) => "an object",
    }
}

/// The application-global holder of the bridge.
///
/// A GPUI global is shared application state, and both the `HostModule`
/// functions and a materialized component can read it from the `App` they are
/// given. Another host in the same `App` replaces it, which matches the
/// production single-window composition.
pub(crate) struct ComparisonBridge {
    state: Rc<RefCell<BridgeState>>,
    /// The application host, so a surface that stores a plugin's answer can
    /// tell the workspace to render the regions that display it.
    owner: RefCell<Option<gpui_kit::WeakEntity<crate::ExtensionHost>>>,
}

impl Global for ComparisonBridge {}

impl ComparisonBridge {
    /// Installs the bridge for this application, or reuses the existing one.
    pub(crate) fn install(cx: &mut App) -> Rc<RefCell<BridgeState>> {
        if let Some(bridge) = cx.try_global::<Self>() {
            return bridge.state.clone();
        }
        let state = Rc::new(RefCell::new(BridgeState::default()));
        cx.set_global(Self {
            state: state.clone(),
            owner: RefCell::new(None),
        });
        state
    }

    /// Record the host a stored answer should re-render.
    pub(crate) fn attach_owner(cx: &mut App, owner: gpui_kit::WeakEntity<crate::ExtensionHost>) {
        if let Some(bridge) = cx.try_global::<Self>() {
            *bridge.owner.borrow_mut() = Some(owner);
        }
    }

    /// Tell the host that plugin-supplied state changed.
    ///
    /// A surface stores its validated data while a frame is being drawn; the
    /// regions that present that data are drawn by the application itself, so
    /// they need the host's observers to run and the next frame to be drawn.
    /// This is what makes a forge review set or a group list appear without the
    /// user touching another control.
    ///
    /// The publish is deferred to the end of the current effect cycle: a
    /// notification issued during a draw only invalidates the view being drawn,
    /// it does not notify the host's observers, so the answer the frame stored
    /// would not reach the workspace that hosts it. Deferring keeps the draw
    /// declarative and lets the runtime coalesce repeated answers into one
    /// notification.
    pub(crate) fn notify_owner(cx: &mut App) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        }
    }

    /// Have the host make the requests a forge provider asked for.
    ///
    /// Like [`Self::notify_owner`], this is deferred: it starts a task on the
    /// host entity, which cannot happen while a frame is being drawn.
    pub(crate) fn start_fetch(cx: &mut App, job: crate::forge::FetchJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_fetch(job, cx));
            });
        }
    }

    /// Have the host send the review the reviewer confirmed, once.
    ///
    /// Deferred like [`Self::start_fetch`]: it starts a task on the host entity.
    pub(crate) fn start_send(cx: &mut App, job: crate::forge::SendJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_submission_send(job, cx));
            });
        }
    }

    /// The bridge's state, if a host installed one.
    pub(crate) fn state(cx: &App) -> Option<Rc<RefCell<BridgeState>>> {
        cx.try_global::<Self>().map(|bridge| bridge.state.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, ReviewGroups,
        ReviewSource, ReviewSourceId, Snapshot, SnapshotId, SourceProvenance,
    };

    const VIEWER: &str = "viewer";
    const GROUPER: &str = "grouper";

    fn comparison() -> Comparison {
        let side = |text: &str| FileSide::present("notes.txt", Content::text(text));
        Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("notes.txt"),
                side("a\n"),
                side("b\n"),
            )],
        )
    }

    /// Load `plugin` as the comparison owner, with one tool, and return its token.
    fn load_viewer(state: &mut BridgeState, plugin: &str) -> u64 {
        state.begin_load(plugin);
        let token = state
            .register_contribution("view", "Viewer", "text/plain", &[])
            .expect("a viewer declares its tool");
        state.finish_load(plugin);
        token
    }

    fn load_grouper(state: &mut BridgeState, plugin: &str) -> u64 {
        state.begin_load(plugin);
        let token = state
            .register_group_provider("groups", "Groups")
            .expect("a grouping package declares its provider");
        state.finish_load(plugin);
        token
    }

    /// Select the viewer's tool on the comparison and return the answerable request.
    fn request(state: &mut BridgeState) -> ActiveRequest {
        let comparison = comparison();
        let generation = state.begin_comparison();
        let input = ArtifactInput::for_file(&comparison, &FileId::new("notes.txt"))
            .expect("a text file is carried");
        assert!(state.select(ComparisonToolSelection::Plugin {
            contribution: "view".to_owned()
        }));
        assert!(state.apply_prepared(generation, Ok(input)));
        state.request().cloned().expect("a request is ready")
    }

    fn result_for(request: &ActiveRequest, plugin: &str) -> PluginComparisonResult {
        PluginComparisonResult {
            plugin: plugin.to_owned(),
            contribution: request.contribution().to_owned(),
            request: request.generation(),
            path: "notes.txt".to_owned(),
            summary: "done".to_owned(),
            original_digest: "00000000".to_owned(),
            modified_digest: "00000000".to_owned(),
            rows: Vec::new(),
        }
    }

    fn review() -> GroupContext {
        let source = ReviewSource::new(
            ReviewSourceId::new("test/review"),
            "Review",
            SourceProvenance::Sample,
        );
        GroupContext::from_review(&source, [&comparison()]).expect("a small review is described")
    }

    #[test]
    fn unloading_one_plugin_leaves_the_other_plugins_contributions_in_place() {
        let mut state = BridgeState::default();
        let viewer = load_viewer(&mut state, VIEWER);
        state.begin_group_review(review());
        let grouper = load_grouper(&mut state, GROUPER);
        assert_ne!(viewer, grouper, "each load has its own session");

        state.unload(VIEWER);
        assert!(
            state.contributions().is_empty(),
            "the viewer's tool is gone"
        );
        assert_eq!(state.selection(), &ComparisonToolSelection::Text);
        assert!(state.group_provider().is_some(), "the grouping stays");
        assert_eq!(state.group_plugin(), Some(GROUPER));

        let viewer = load_viewer(&mut state, VIEWER);
        state.unload(GROUPER);
        assert!(state.group_provider().is_none(), "the groups are gone");
        assert_eq!(state.contributions().len(), 1, "the viewer's tool stays");
        assert_eq!(state.plugin(), Some(VIEWER));
        assert_eq!(state.session(), viewer);
    }

    #[test]
    fn a_family_another_plugin_already_provides_is_refused_and_leaves_it_untouched() {
        let mut state = BridgeState::default();
        load_viewer(&mut state, VIEWER);

        state.begin_load("second-viewer");
        let refusal = state
            .register_contribution("other", "Other", "text/plain", &[])
            .expect_err("a second plugin cannot take the comparison family");
        assert!(
            refusal.contains("already provided by `viewer`"),
            "{refusal}"
        );
        state.fail_load("second-viewer");

        assert_eq!(state.plugin(), Some(VIEWER));
        assert_eq!(state.contributions().len(), 1, "the first viewer is intact");
    }

    #[test]
    fn a_comparison_result_from_an_unloaded_load_is_dropped_even_after_a_reload() {
        let mut state = BridgeState::default();
        let old_token = load_viewer(&mut state, VIEWER);
        let old_request = request(&mut state);
        let late = result_for(&old_request, VIEWER);

        state.unload(VIEWER);
        assert!(
            !state.store_result(old_token, late.clone()),
            "nothing is waiting for an unloaded plugin's answer"
        );

        // The same plugin loads again and the same comparison is selected: the
        // request looks identical, but it belongs to a new load.
        let new_token = load_viewer(&mut state, VIEWER);
        let new_request = request(&mut state);
        assert_eq!(new_request.generation(), old_request.generation() + 1);
        let same_generation = ActiveRequest {
            generation: old_request.generation(),
            ..new_request.clone()
        };
        let late = result_for(&same_generation, VIEWER);
        state.request = Some(same_generation);
        assert!(
            !state.store_result(old_token, late.clone()),
            "the old load's token cannot answer the new load's request"
        );
        assert!(state.result().is_none());
        assert!(state.store_result(new_token, late), "the current load can");
    }

    #[test]
    fn groups_from_an_unloaded_provider_are_dropped_even_after_a_reload() {
        let mut state = BridgeState::default();
        state.begin_group_review(review());
        let old_token = load_grouper(&mut state, GROUPER);
        let generation = state.group_request().expect("a request").generation();

        state.unload(GROUPER);
        assert!(
            !state.store_groups(old_token, generation, ReviewGroups::new([])),
            "no provider is waiting"
        );

        let new_token = load_grouper(&mut state, GROUPER);
        assert_eq!(
            state.group_request().map(GroupRequest::generation),
            Some(generation),
            "the same review is offered to the new load under the same generation"
        );
        assert!(
            !state.store_groups(old_token, generation, ReviewGroups::new([])),
            "the old load's token cannot answer the new load's request"
        );
        assert!(state.store_groups(new_token, generation, ReviewGroups::new([])));
    }
}
