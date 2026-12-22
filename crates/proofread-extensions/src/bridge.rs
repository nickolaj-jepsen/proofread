use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::ActionFamily;
use crate::analyzer::{AnalysisEnd, AnalysisSubject, Analyzer, AnalyzerFamily, PendingAsk};
use crate::filter::FilterFamily;
use crate::group::{GroupContext, GroupRequest, GroupState, GroupingState};
use crate::handoff::{
    HandoffAsk, HandoffDocument, HandoffFamily, HandoffFormat, HandoffState, ListsCommits,
};

use gpui_kit::{App, Global};
use proofread_review::ArtifactInput;

pub const HOST_MODULE: &str = "proofread";

pub const REGISTER_FUNCTION: &str = "register_comparison_tool";

pub const COMPONENT: &str = "ComparisonSurface";

pub const RESULT_SCHEMA: &str = "proofread.comparison-result/1";

const MAX_CONTRIBUTIONS: usize = 4;

const MAX_CONTRIBUTION_ID: usize = 64;

const MAX_CONTRIBUTION_TITLE: usize = 64;

const MAX_MEDIA_TYPE: usize = 128;

const MAX_SOURCE_MEDIA_TYPES: usize = 4;

const MAX_RESULT_ROWS: usize = 128;

const MAX_RESULT_ROW_TEXT: usize = 256;

const MAX_RESULT_SUMMARY: usize = 256;

const MAX_RESULT_DIGEST: usize = 64;

const MIN_RESULT_DIGEST: usize = 8;

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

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

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn source_media_types(&self) -> &[String] {
        &self.source_media_types
    }

    pub fn accepts_media(&self, media_type: &str) -> bool {
        self.media_type == media_type
            || self
                .source_media_types
                .iter()
                .any(|accepted| accepted == media_type)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ComparisonToolSelection {
    #[default]
    Text,
    Plugin {
        contribution: String,
    },
}

impl ComparisonToolSelection {
    pub fn contribution(&self) -> Option<&str> {
        match self {
            Self::Text => None,
            Self::Plugin { contribution } => Some(contribution),
        }
    }
}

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

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_changed(&self) -> bool {
        self.changed
    }
}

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
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn contribution(&self) -> &str {
        &self.contribution
    }

    pub fn request(&self) -> u64 {
        self.request
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn original_digest(&self) -> &str {
        &self.original_digest
    }

    pub fn modified_digest(&self) -> &str {
        &self.modified_digest
    }

    pub fn rows(&self) -> &[ComparisonResultRow] {
        &self.rows
    }
}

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

    pub fn message(&self) -> &str {
        &self.message
    }
}

pub(crate) enum Prepared {
    Ready(Box<ArtifactInput>),
    Unsupported(String),
}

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

#[derive(Default)]
pub(crate) struct BridgeState {
    session: u64,
    plugin: Option<String>,
    names: std::collections::BTreeMap<String, String>,
    loading: Option<(String, u64)>,
    group_owner: Option<(String, u64)>,
    contributions: Vec<ComparisonToolContribution>,
    selection: ComparisonToolSelection,
    generation: u64,
    prepared: Option<Prepared>,
    preparing: bool,
    request: Option<ActiveRequest>,
    result: Option<PluginComparisonResult>,
    error: Option<PluginComparisonError>,
    groups: GroupState,
    handoff: HandoffFamily,
    analyzers: AnalyzerFamily,
    filters: FilterFamily,
    actions: ActionFamily,
    viewers: crate::viewer::ViewerFamily,
}

impl BridgeState {
    pub(crate) fn begin_load(&mut self, plugin: &str) -> u64 {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.loading = Some((plugin.to_owned(), session));
        session
    }

    pub(crate) fn name_plugin(&mut self, plugin: &str, name: &str) {
        self.names.insert(plugin.to_owned(), name.to_owned());
    }

    pub(crate) fn plugin_name(&self, plugin: &str) -> String {
        self.names
            .get(plugin)
            .cloned()
            .unwrap_or_else(|| plugin.to_owned())
    }

    pub(crate) fn finish_load(&mut self, plugin: &str) {
        if self
            .loading
            .as_ref()
            .is_some_and(|(loading, _)| loading == plugin)
        {
            self.loading = None;
        }
    }

    pub(crate) fn fail_load(&mut self, plugin: &str) {
        self.release(plugin);
        self.loading = None;
    }

    pub(crate) fn unload(&mut self, plugin: &str) {
        self.release(plugin);
    }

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
        self.viewers.unload(plugin);
    }

    fn clear_comparison_owner(&mut self) {
        self.session = 0;
        self.plugin = None;
        self.contributions.clear();
        self.selection = ComparisonToolSelection::Text;
        self.request = None;
        self.result = None;
        self.error = None;
        // `prepared` and `generation` are deliberately *not* reset. The
        // prepared artifact belongs to the comparison the workspace is showing,
        // not to the plugin, so a later load may still ask a new tool about the
        // same artifact.
    }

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
                "comparison tools are already provided by `{owner}`; turn that plugin off before \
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

    pub(crate) fn contributions(&self) -> &[ComparisonToolContribution] {
        &self.contributions
    }

    pub(crate) fn selection(&self) -> &ComparisonToolSelection {
        &self.selection
    }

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

    pub(crate) fn begin_comparison(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.prepared = None;
        self.preparing = false;
        self.request = None;
        self.result = None;
        self.error = None;
        self.generation
    }

    pub(crate) fn mark_preparing(&mut self, generation: u64) {
        if generation == self.generation {
            self.preparing = true;
        }
    }

    pub(crate) fn preparing(&self) -> bool {
        self.preparing
    }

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

    fn rebuild_request(&mut self) {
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

    pub(crate) fn request(&self) -> Option<&ActiveRequest> {
        self.request.as_ref()
    }

    pub(crate) fn session(&self) -> u64 {
        self.session
    }

    pub(crate) fn plugin(&self) -> Option<&str> {
        self.plugin.as_deref()
    }

    pub(crate) fn result(&self) -> Option<&PluginComparisonResult> {
        self.result.as_ref()
    }

    pub(crate) fn error(&self) -> Option<&PluginComparisonError> {
        self.error.as_ref()
    }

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

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.result = None;
        self.error = Some(PluginComparisonError::new(message));
    }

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
                "review groups are already provided by `{owner}`; turn that plugin off before \
                 loading `{plugin}`"
            ));
        }
        let session = self.groups.register_provider(id, title, session)?;
        self.group_owner = Some((plugin, session));
        Ok(session)
    }

    pub(crate) fn register_handoff_format(
        &mut self,
        id: &str,
        title: &str,
        media_type: &str,
        commits: ListsCommits,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::handoff::HANDOFF_HOST_FUNCTION
            ));
        };
        self.handoff
            .register(&plugin, session, id, title, media_type, commits)
    }

    pub(crate) fn handoff_formats(&self) -> Vec<HandoffFormat> {
        self.handoff.formats()
    }

    pub(crate) fn handoff_format(&self, id: &str) -> Option<&HandoffFormat> {
        self.handoff.format(id)
    }

    pub(crate) fn handoff_session(&self, id: &str) -> u64 {
        self.handoff.session_of(id)
    }

    pub(crate) fn handoff_ask(&self) -> Option<&HandoffAsk> {
        self.handoff.current()
    }

    pub(crate) fn handoff_settled(&self) -> bool {
        self.handoff.is_settled()
    }

    pub(crate) fn ask_handoff(
        &mut self,
        format: &str,
        request: proofread_review::HandoffRequest,
    ) -> Result<bool, String> {
        self.handoff.ask(format, request)
    }

    pub(crate) fn forget_handoff(&mut self) -> bool {
        self.handoff.forget()
    }

    pub(crate) fn store_handoff(
        &mut self,
        token: u64,
        generation: u64,
        document: HandoffDocument,
    ) -> bool {
        self.handoff.store(token, generation, document)
    }

    pub(crate) fn fail_handoff(&mut self, token: u64, generation: u64, message: String) -> bool {
        self.handoff.fail(token, generation, message)
    }

    pub(crate) fn handoff_state(&self) -> HandoffState {
        self.handoff.state()
    }

    pub(crate) fn register_finding_action(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::action::ACTION_HOST_FUNCTION
            ));
        };
        self.actions.register(&plugin, session, id, title)
    }

    pub(crate) fn actions(&self) -> &ActionFamily {
        &self.actions
    }

    pub(crate) fn actions_mut(&mut self) -> &mut ActionFamily {
        &mut self.actions
    }

    pub(crate) fn register_file_filter(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::filter::FILTER_HOST_FUNCTION
            ));
        };
        self.filters.register(&plugin, session, id, title)
    }

    pub(crate) fn filters(&self) -> &FilterFamily {
        &self.filters
    }

    pub(crate) fn filters_mut(&mut self) -> &mut FilterFamily {
        &mut self.filters
    }

    pub(crate) fn register_file_viewer(
        &mut self,
        id: &str,
        title: &str,
        options: &crate::viewer::ViewerOptions,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::viewer::VIEWER_HOST_FUNCTION
            ));
        };
        self.viewers.register(&plugin, session, id, title, options)
    }

    pub(crate) fn viewers(&self) -> &crate::viewer::ViewerFamily {
        &self.viewers
    }

    pub(crate) fn viewers_mut(&mut self) -> &mut crate::viewer::ViewerFamily {
        &mut self.viewers
    }

    pub(crate) fn register_analyzer(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::analyzer::ANALYZER_HOST_FUNCTION
            ));
        };
        self.analyzers.register(&plugin, session, id, title)
    }

    pub(crate) fn analyzers(&self) -> Vec<Analyzer> {
        self.analyzers.analyzers()
    }

    pub(crate) fn analyzer(&self, id: &str) -> Option<&Analyzer> {
        self.analyzers.analyzer(id)
    }

    pub(crate) fn analyzer_session(&self, id: &str) -> u64 {
        self.analyzers.session_of(id)
    }

    pub(crate) fn start_analysis(
        &mut self,
        analyzer: &str,
        subject: &AnalysisSubject,
    ) -> Result<u64, String> {
        self.analyzers.start(analyzer, subject)
    }

    pub(crate) fn pending_analysis(&self, analyzer: &str, token: u64) -> Option<PendingAsk> {
        self.analyzers.pending_for(analyzer, token)
    }

    pub(crate) fn pending_analyses(&self) -> Vec<(u64, String)> {
        self.analyzers.pending()
    }

    pub(crate) fn answer_analysis(
        &mut self,
        token: u64,
        generation: u64,
        answer: Result<gpui_shell::ComponentDataValue, String>,
    ) -> bool {
        self.analyzers.answer(token, generation, answer)
    }

    pub(crate) fn expire_analysis(&mut self, generation: u64, message: &str) -> bool {
        self.analyzers.expire(generation, message)
    }

    pub(crate) fn take_analysis_ends(&mut self) -> Vec<AnalysisEnd> {
        self.analyzers.take_ends()
    }

    pub(crate) fn has_analysis_ends(&self) -> bool {
        self.analyzers.has_ends()
    }

    pub(crate) fn group_session(&self) -> u64 {
        self.group_owner.as_ref().map_or(0, |(_, session)| *session)
    }

    pub(crate) fn group_plugin(&self) -> Option<&str> {
        self.group_owner.as_ref().map(|(plugin, _)| plugin.as_str())
    }

    pub(crate) fn begin_group_review(&mut self, context: GroupContext) -> u64 {
        self.groups.begin_review(context)
    }

    pub(crate) fn group_provider(&self) -> Option<&crate::group::GroupingProviderContribution> {
        self.groups.provider()
    }

    pub(crate) fn suspend_group_review(&mut self) {
        self.groups.suspend_review();
    }

    pub(crate) fn fail_group_review(&mut self, message: String) {
        self.groups.fail_review(message);
    }

    pub(crate) fn group_request(&self) -> Option<&GroupRequest> {
        self.groups.request()
    }

    pub(crate) fn groups_for(
        &self,
        request: &GroupRequest,
    ) -> Option<&proofread_review::ReviewGroups> {
        self.groups.groups_for(request)
    }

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

    pub(crate) fn fail_groups(&mut self, message: impl Into<String>) {
        self.groups.fail(message);
    }

    pub(crate) fn grouping_state(&self) -> GroupingState {
        self.groups.state(self.group_owner.is_some())
    }
}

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

pub(crate) struct ComparisonBridge {
    state: Rc<RefCell<BridgeState>>,
    owner: RefCell<Option<gpui_kit::WeakEntity<crate::ExtensionHost>>>,
}

impl Global for ComparisonBridge {}

impl ComparisonBridge {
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

    pub(crate) fn attach_owner(cx: &mut App, owner: gpui_kit::WeakEntity<crate::ExtensionHost>) {
        if let Some(bridge) = cx.try_global::<Self>() {
            *bridge.owner.borrow_mut() = Some(owner);
        }
    }

    /// The publish is deferred to the end of the current effect cycle: a
    /// notification issued during a draw only invalidates the view being drawn,
    /// it does not notify the host's observers, so the answer the frame stored
    /// would not reach the workspace that hosts it.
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

    pub(crate) fn start_act(cx: &mut App, job: crate::forge::SendJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_act_send(job, cx));
            });
        }
    }

    pub(crate) fn state(cx: &App) -> Option<Rc<RefCell<BridgeState>>> {
        cx.try_global::<Self>().map(|bridge| bridge.state.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, ReviewGroups,
        ReviewSourceId, Snapshot, SnapshotId,
    };
    use proofread_review_id::{ReviewSource, SourceProvenance};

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
